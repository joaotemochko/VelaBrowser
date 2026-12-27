/* host_sys.c — syscalls do Pulsar sobre Windows e Linux. */
#include "pulsar.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <bcrypt.h>
#include <shlobj.h>

static LARGE_INTEGER qpf;
u64 sys_time_ms(void){
    if(!qpf.QuadPart) QueryPerformanceFrequency(&qpf);
    LARGE_INTEGER c; QueryPerformanceCounter(&c);
    return (u64)(c.QuadPart * 1000 / qpf.QuadPart);
}
void sys_sleep(u64 ms){ Sleep((DWORD)ms); }
void sys_yield(void){ SwitchToThread(); }
i64 sys_getrandom(void* buf, u64 n){
    if(!buf || !n) return 1;
    return BCryptGenRandom(NULL, (PUCHAR)buf, (ULONG)n, BCRYPT_USE_SYSTEM_PREFERRED_RNG) == 0 ? (i64)n : 0;
}
void sys_sysinfo(SysInfo* si){
    MEMORYSTATUSEX m; m.dwLength = sizeof m; GlobalMemoryStatusEx(&m);
    SYSTEM_INFO s; GetSystemInfo(&s);
    si->mem_total_kb = m.ullTotalPhys / 1024; si->mem_free_kb = m.ullAvailPhys / 1024; si->cpus = s.dwNumberOfProcessors;
}
int sys_futex_wait(volatile u32* addr, u32 val, u64 timeout_ms){
    return WaitOnAddress((volatile void*)addr, &val, sizeof val, timeout_ms ? (DWORD)timeout_ms : INFINITE) ? 0 : -1;
}
int sys_futex_wake(volatile u32* addr, int n){
    if(n == 1) WakeByAddressSingle((void*)addr); else WakeByAddressAll((void*)addr);
    return 0;
}
typedef struct { void (*fn)(void*); void* arg; } Start;
static DWORD WINAPI thread_main(LPVOID p){ Start s = *(Start*)p; free(p); s.fn(s.arg); return 0; }
int thread_spawn(void (*fn)(void*), void* arg, u64 stack){
    Start* s = (Start*)malloc(sizeof *s); s->fn = fn; s->arg = arg;
    /* pilha maior que no Pulsar: QuickJS e layout recursivo no Windows usam mais */
    threads_started = 1;
    HANDLE h = CreateThread(NULL, (SIZE_T)(stack < (4u << 20) ? (4u << 20) : stack), thread_main, s, STACK_SIZE_PARAM_IS_A_RESERVATION, NULL);
    if(!h){ free(s); return -1; }
    CloseHandle(h);
    return 0;
}
void mutex_lock(Mutex* m){
    int spins = 0;
    while(InterlockedCompareExchange(&m->v, 1, 0) != 0){ if(++spins > 64){ SwitchToThread(); spins = 0; } else YieldProcessor(); }
}
void mutex_unlock(Mutex* m){ InterlockedExchange(&m->v, 0); }

/* ------------------------------------------------------------------ rede */
static int net_ready = 0;
static void net_init_once(void){ if(!net_ready){ WSADATA w; WSAStartup(MAKEWORD(2, 2), &w); net_ready = 1; } }
#define SOCK_INVALID INVALID_SOCKET
#define closesock closesocket
static int would_block(void){ int e = WSAGetLastError(); return e == WSAEWOULDBLOCK || e == WSAEINPROGRESS || e == WSAEINTR; }
static void set_nonblock(SOCKET s){ u_long one = 1; ioctlsocket(s, FIONBIO, &one); }
typedef SOCKET sock_t;

const char* host_profile_dir(void){
    static char dir[MAX_PATH * 2];
    if(!dir[0]){
        char base[MAX_PATH];
        if(SHGetFolderPathA(NULL, CSIDL_LOCAL_APPDATA, NULL, 0, base) != S_OK) snprintf(base, sizeof base, ".");
        snprintf(dir, sizeof dir, "%s\\Vela\\Perfil", base);
        char tmp[MAX_PATH * 2]; snprintf(tmp, sizeof tmp, "%s\\Vela", base);
        CreateDirectoryA(tmp, NULL); CreateDirectoryA(dir, NULL);
    }
    return dir;
}
/* falha (acesso invalido etc.): grava excecao e pilha no log para o addr2line */
static LONG WINAPI crash_filter(EXCEPTION_POINTERS* ep){
    void* frames[48];
    USHORT n = RtlCaptureStackBackTrace(0, 48, frames, NULL);
    uintptr_t base = (uintptr_t)GetModuleHandleA(NULL);
    fprintf(stdout, "[vela] FALHA: excecao 0x%08lx em +0x%llx (le/escreve 0x%llx)\n",
            ep->ExceptionRecord->ExceptionCode,
            (unsigned long long)((uintptr_t)ep->ExceptionRecord->ExceptionAddress - base),
            (unsigned long long)(ep->ExceptionRecord->NumberParameters > 1 ? ep->ExceptionRecord->ExceptionInformation[1] : 0));
    for(USHORT i = 0; i < n; i++){
        uintptr_t a = (uintptr_t)frames[i];
        if(a >= base && a < base + 0x10000000) fprintf(stdout, "[vela]   +0x%llx\n", (unsigned long long)(a - base));
    }
    fflush(stdout);
    return EXCEPTION_CONTINUE_SEARCH;
}
void host_crash_handler(void){ SetUnhandledExceptionFilter(crash_filter); }

void host_message(const char* title, const char* text){
    wchar_t wt[256], wx[2048];
    MultiByteToWideChar(CP_UTF8, 0, title, -1, wt, 256);
    MultiByteToWideChar(CP_UTF8, 0, text, -1, wx, 2048);
    MessageBoxW(NULL, wx, wt, MB_OK | MB_ICONINFORMATION);
}

#else /* --------------------------------------------------------- Linux */
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <arpa/inet.h>
#include <pthread.h>
#include <sched.h>
#include <sys/random.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/sysinfo.h>
#include <linux/futex.h>
#include <unistd.h>
#include <poll.h>

u64 sys_time_ms(void){ struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return (u64)t.tv_sec * 1000 + (u64)t.tv_nsec / 1000000; }
void sys_sleep(u64 ms){ struct timespec t = { (time_t)(ms / 1000), (long)(ms % 1000) * 1000000 }; nanosleep(&t, NULL); }
void sys_yield(void){ sched_yield(); }
i64 sys_getrandom(void* buf, u64 n){
    if(!buf || !n) return 1;
    u64 got = 0;
    while(got < n){ ssize_t r = getrandom((u8*)buf + got, n - got, 0); if(r <= 0) return 0; got += (u64)r; }
    return (i64)n;
}
void sys_sysinfo(SysInfo* si){
    struct sysinfo s; sysinfo(&s);
    si->mem_total_kb = (u64)s.totalram * s.mem_unit / 1024; si->mem_free_kb = (u64)s.freeram * s.mem_unit / 1024;
    si->cpus = (u32)sysconf(_SC_NPROCESSORS_ONLN);
}
int sys_futex_wait(volatile u32* addr, u32 val, u64 timeout_ms){
    struct timespec t = { (time_t)(timeout_ms / 1000), (long)(timeout_ms % 1000) * 1000000 };
    return (int)syscall(SYS_futex, addr, FUTEX_WAIT_PRIVATE, val, timeout_ms ? &t : NULL, NULL, 0);
}
int sys_futex_wake(volatile u32* addr, int n){ return (int)syscall(SYS_futex, addr, FUTEX_WAKE_PRIVATE, n, NULL, NULL, 0); }
typedef struct { void (*fn)(void*); void* arg; } Start;
static void* thread_main(void* p){ Start s = *(Start*)p; free(p); s.fn(s.arg); return NULL; }
int thread_spawn(void (*fn)(void*), void* arg, u64 stack){
    Start* s = (Start*)malloc(sizeof *s); s->fn = fn; s->arg = arg;
    pthread_attr_t at; pthread_attr_init(&at);
    pthread_attr_setstacksize(&at, stack < (4u << 20) ? (4u << 20) : stack);
    pthread_attr_setdetachstate(&at, PTHREAD_CREATE_DETACHED);
    threads_started = 1;
    pthread_t t;
    int r = pthread_create(&t, &at, thread_main, s);
    pthread_attr_destroy(&at);
    if(r){ free(s); return -1; }
    return 0;
}
void mutex_lock(Mutex* m){
    int spins = 0;
    while(__atomic_exchange_n(&m->v, 1, __ATOMIC_ACQUIRE)){ if(++spins > 64){ sched_yield(); spins = 0; } }
}
void mutex_unlock(Mutex* m){ __atomic_store_n(&m->v, 0, __ATOMIC_RELEASE); }

static void net_init_once(void){}
#define SOCK_INVALID (-1)
#define closesock close
static int would_block(void){ return errno == EAGAIN || errno == EWOULDBLOCK || errno == EINPROGRESS || errno == EINTR; }
static void set_nonblock(int s){ fcntl(s, F_SETFL, fcntl(s, F_GETFL) | O_NONBLOCK); }
typedef int sock_t;

const char* host_profile_dir(void){
    static char dir[1024];
    if(!dir[0]){
        const char* x = getenv("XDG_DATA_HOME");
        char base[900];
        if(x && *x) snprintf(base, sizeof base, "%s", x);
        else snprintf(base, sizeof base, "%s/.local/share", getenv("HOME") ? getenv("HOME") : ".");
        char tmp[1000]; snprintf(tmp, sizeof tmp, "%s/vela", base);
        mkdir(base, 0700); mkdir(tmp, 0700);
        snprintf(dir, sizeof dir, "%s/perfil", tmp);
        mkdir(dir, 0700);
    }
    return dir;
}
void host_message(const char* title, const char* text){ fprintf(stderr, "[%s] %s\n", title, text); }
#endif

/* ------------------------------------------------------------ comum */
void puts_(const char* s){ fputs(s, stdout); fflush(stdout); }
#ifdef _WIN32
char* strndup(const char* s, size_t n){
    size_t l = 0; while(l < n && s[l]) l++;
    char* d = (char*)malloc(l + 1);
    if(d){ memcpy(d, s, l); d[l] = 0; }
    return d;
}
#endif
volatile int threads_started = 0;
u32 cpu_count(void){ SysInfo si; sys_sysinfo(&si); return si.cpus ? si.cpus : 1; }
u64 sys_rtc(void){ return (u64)time(NULL); }
void sys_exit(void){ exit(0); }

int host_dns_resolve(const char* name, u32* ip){
    net_init_once();
    struct addrinfo hints, *res = NULL;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = AF_INET;           /* o motor fala IPv4 (sys_tcp_connect recebe u32) */
    hints.ai_socktype = SOCK_STREAM;
    if(getaddrinfo(name, NULL, &hints, &res) != 0 || !res) return 0;
    struct sockaddr_in* a = (struct sockaddr_in*)res->ai_addr;
    *ip = ntohl(a->sin_addr.s_addr);
    freeaddrinfo(res);
    return 1;
}

/* estado de conexao por socket: 0 conectando, 1 conectado */
#define MAXSOCK 256
static struct { i64 s; int state; } socks[MAXSOCK];
static Mutex socks_lock = MUTEX_INIT;
static int* sock_state(i64 s, int create){
    for(int i = 0; i < MAXSOCK; i++) if(socks[i].s == s + 1) return &socks[i].state;
    if(!create) return NULL;
    for(int i = 0; i < MAXSOCK; i++) if(!socks[i].s){ socks[i].s = s + 1; socks[i].state = 0; return &socks[i].state; }
    return NULL;
}

i64 sys_tcp_connect(u32 ip, u16 port){
    net_init_once();
    sock_t s = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if(s == SOCK_INVALID) return -1;
    set_nonblock(s);
    int one = 1; setsockopt(s, IPPROTO_TCP, TCP_NODELAY, (const char*)&one, sizeof one);
    struct sockaddr_in a; memset(&a, 0, sizeof a);
    a.sin_family = AF_INET; a.sin_port = htons(port); a.sin_addr.s_addr = htonl(ip);
    int r = connect(s, (struct sockaddr*)&a, sizeof a);
    if(r != 0 && !would_block()){ closesock(s); return -1; }
    mutex_lock(&socks_lock);
    int* st = sock_state((i64)s, 1);
    if(st) *st = r == 0;
    mutex_unlock(&socks_lock);
    return (i64)s;
}

i64 sys_tcp_status(i64 s){
    if(s < 0) return -1;
    mutex_lock(&socks_lock);
    int* st = sock_state(s, 0);
    int known = st ? *st : -1;
    mutex_unlock(&socks_lock);
    if(known == 1) return 1;
    if(known < 0) return -1;
    /* conectando: pergunta ao SO sem esperar */
    fd_set w, e; FD_ZERO(&w); FD_ZERO(&e); FD_SET((sock_t)s, &w); FD_SET((sock_t)s, &e);
    struct timeval tv = { 0, 0 };
    int r = select((int)s + 1, NULL, &w, &e, &tv);
    if(r <= 0) return 0;
    int err = 0; socklen_t el = sizeof err;
    getsockopt((sock_t)s, SOL_SOCKET, SO_ERROR, (char*)&err, &el);
    if(FD_ISSET((sock_t)s, &e) || err) return 2;
    mutex_lock(&socks_lock);
    st = sock_state(s, 0); if(st) *st = 1;
    mutex_unlock(&socks_lock);
    return 1;
}

i64 sys_tcp_send(i64 s, const void* b, u64 n){
#ifdef _WIN32
    int r = send((sock_t)s, (const char*)b, (int)(n > 1 << 30 ? 1 << 30 : n), 0);
#else
    ssize_t r = send((sock_t)s, b, n, MSG_NOSIGNAL);
#endif
    if(r >= 0) return (i64)r;
    return would_block() ? 0 : -1;
}

i64 sys_tcp_recv(i64 s, void* b, u64 n){
#ifdef _WIN32
    int r = recv((sock_t)s, (char*)b, (int)(n > 1 << 30 ? 1 << 30 : n), 0);
#else
    ssize_t r = recv((sock_t)s, b, n, 0);
#endif
    if(r > 0) return (i64)r;
    if(r == 0) return -1;              /* o par fechou */
    return would_block() ? -2 : -1;
}

void sys_tcp_close(i64 s){
    if(s < 0) return;
    mutex_lock(&socks_lock);
    for(int i = 0; i < MAXSOCK; i++) if(socks[i].s == s + 1) socks[i].s = 0;
    mutex_unlock(&socks_lock);
    closesock((sock_t)s);
}
