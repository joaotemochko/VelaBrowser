//! Backend de Linux e Windows (biblioteca padrao do Rust).

use crate::{new_key, Clock, Entropy, KeyStore, MasterKey, Platform, PlatformError, MASTER_KEY_LEN};
use std::fs;
use std::path::{Path, PathBuf};

#[cfg(windows)]
mod tpm;
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

pub struct StdClock;

fn start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

impl Clock for StdClock {
    fn unix_time(&self) -> i64 {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_secs() as i64,
            Err(e) => -(e.duration().as_secs() as i64),
        }
    }
    fn monotonic_ms(&self) -> u64 {
        start().elapsed().as_millis() as u64
    }
}

pub struct OsEntropy;

impl Entropy for OsEntropy {
    fn fill(&self, out: &mut [u8]) -> Result<(), PlatformError> {
        getrandom::getrandom(out).map_err(|_| PlatformError::Entropy)
    }
}

/// Chave mestra guardada no diretorio do perfil, protegida pelo SO.
///
/// * Windows: chave cifrada pelo **TPM** (chave RSA nao exportavel do
///   Microsoft Platform Crypto Provider) e o resultado embrulhado pela
///   **DPAPI** do usuario. Copiar `master.key` para outra maquina nao serve:
///   nem a senha do usuario (que abre a DPAPI offline) abre o TPM. Sem TPM,
///   so DPAPI.
/// * Linux/Unix: o arquivo e criado com permissao 0600. Isso protege contra
///   outros usuarios, mas nao contra malware rodando como o mesmo usuario;
///   o proximo passo e usar o TPM (tpm2-tss) ou o Secret Service.
pub struct ProfileKeyStore {
    path: PathBuf,
    /// Pasta para onde foi movido um perfil de outro PC/usuario nesta execucao.
    quarantined: std::sync::Mutex<Option<PathBuf>>,
    /// Nome da chave no TPM (testes usam outro nome).
    pub tpm_key_name: String,
    /// `false` desliga o TPM (ou variavel de ambiente `VELA_NO_TPM=1`).
    pub use_tpm: bool,
}

impl ProfileKeyStore {
    pub fn new(profile_dir: &Path) -> Self {
        Self {
            path: profile_dir.join("master.key"),
            quarantined: std::sync::Mutex::new(None),
            tpm_key_name: String::from(DEFAULT_TPM_KEY),
            use_tpm: std::env::var_os("VELA_NO_TPM").is_none(),
        }
    }

    /// Se nesta execucao um perfil de outro PC/usuario foi bloqueado, onde ele ficou.
    pub fn quarantined(&self) -> Option<PathBuf> {
        self.quarantined.lock().ok()?.clone()
    }

    /// Bloqueia um perfil que esta maquina nao abre: chave, cookies e
    /// historico (`*.vela`) vao para `bloqueado-<segundos>/`, intactos (o dono
    /// pode levar de volta ao PC dele). Nada e apagado.
    fn quarantine(&self) -> Result<PathBuf, PlatformError> {
        let dir = self.path.parent().ok_or(PlatformError::Io("perfil sem pasta"))?;
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let q = dir.join(format!("bloqueado-{stamp}"));
        fs::create_dir_all(&q).map_err(|_| PlatformError::Io("criar pasta de bloqueio"))?;
        for e in fs::read_dir(dir).map_err(|_| PlatformError::Io("listar perfil"))?.flatten() {
            let name = e.file_name();
            let n = name.to_string_lossy();
            if n == "master.key" || n.ends_with(".vela") {
                fs::rename(e.path(), q.join(&name)).map_err(|_| PlatformError::Io("mover arquivo bloqueado"))?;
            }
        }
        if let Ok(mut g) = self.quarantined.lock() {
            *g = Some(q.clone());
        }
        Ok(q)
    }

    /// Apaga o perfil da chave: arquivo e chave do TPM ("esquecer este perfil").
    pub fn forget(&self) {
        let _ = fs::remove_file(&self.path);
        // A chave padrao do TPM e compartilhada por todos os perfis deste
        // usuario: apaga-la tornaria os outros perfis ilegiveis. So chaves
        // proprias (testes) sao apagadas.
        #[cfg(windows)]
        if self.tpm_key_name != DEFAULT_TPM_KEY {
            tpm::delete(&self.tpm_key_name);
        }
    }

    /// Como a chave esta protegida hoje (para o painel de seguranca).
    pub fn protection(&self) -> Option<&'static str> {
        let blob = fs::read(&self.path).ok()?;
        Some(if blob.starts_with(MAGIC_V2) && blob.get(8).is_some_and(|f| f & FLAG_TPM != 0) {
            "TPM + DPAPI"
        } else if cfg!(windows) {
            "DPAPI"
        } else {
            "arquivo 0600"
        })
    }

    fn encode(&self, k: &[u8]) -> Result<Vec<u8>, PlatformError> {
        let (flag, wrapped_key) = match self.use_tpm.then(|| tpm_wrap(&self.tpm_key_name, k)).flatten() {
            Some(w) => (FLAG_TPM | FLAG_CHECK, w),
            None => (FLAG_CHECK, k.to_vec()),
        };
        // check || chave (ou TPM(chave)), tudo dentro da DPAPI
        let mut inner = Zeroizing::new(key_check(k).to_vec());
        inner.extend_from_slice(&wrapped_key);
        let wrapped = os_protect(&inner)?;
        let mut blob = Vec::with_capacity(9 + wrapped.len());
        blob.extend_from_slice(MAGIC_V2);
        blob.push(flag);
        blob.extend_from_slice(&wrapped);
        Ok(blob)
    }

    fn decode(&self, blob: &[u8]) -> Result<(MasterKey, bool), PlatformError> {
        let (raw, check, migrate) = if blob.starts_with(MAGIC_V2) && blob.len() > 9 {
            let flag = blob[8];
            let mut inner = os_unprotect(&blob[9..])?;
            let check = if flag & FLAG_CHECK != 0 {
                if inner.len() < CHECK_LEN {
                    return Err(PlatformError::Corrupt);
                }
                let c: [u8; CHECK_LEN] = inner[..CHECK_LEN].try_into().expect("tamanho");
                inner = Zeroizing::new(inner[CHECK_LEN..].to_vec());
                Some(c)
            } else {
                None
            };
            let raw = if flag & FLAG_TPM != 0 { tpm_unwrap(&self.tpm_key_name, &inner)? } else { inner };
            // regrava: TPM disponivel agora, perfil sem verificacao, ou Unix sem vinculo de maquina
            let migrate = (flag & FLAG_TPM == 0 && self.use_tpm && tpm_available())
                || check.is_none()
                || (cfg!(not(windows)) && !blob[9..].starts_with(b"MB1"));
            if flag & FLAG_TPM != 0 && raw.len() != MASTER_KEY_LEN {
                // o TPM "decifrou" com a chave errada: e o TPM de outro PC
                return Err(PlatformError::ForeignProfile);
            }
            (raw, check, migrate)
        } else if blob.starts_with(MAGIC_V1) {
            (os_unprotect(&blob[MAGIC_V1.len()..])?, None, true)
        } else {
            return Err(PlatformError::Corrupt);
        };
        if raw.len() != MASTER_KEY_LEN {
            return Err(PlatformError::Corrupt);
        }
        if let Some(c) = check {
            if key_check(&raw) != c {
                return Err(PlatformError::ForeignProfile);
            }
        }
        let mut k = Zeroizing::new([0u8; MASTER_KEY_LEN]);
        k.copy_from_slice(&raw);
        Ok((k, migrate))
    }
}

/// Verificacao da chave: SHA-256 truncado de um rotulo + a chave. Prova que
/// o TPM/DPAPI devolveu a chave certa (um TPM de outro PC pode "decifrar"
/// sem erro e devolver lixo). Nao revela nada da chave de 256 bits.
fn key_check(k: &[u8]) -> [u8; CHECK_LEN] {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(b"vela-key-check-v1");
    h.update(k);
    let d = h.finalize();
    let mut out = [0u8; CHECK_LEN];
    out.copy_from_slice(&d[..CHECK_LEN]);
    out
}

const CHECK_LEN: usize = 16;

/// Chave RSA do Vela no TPM do usuario (uma por usuario, embrulha a chave
/// mestra de cada perfil).
pub const DEFAULT_TPM_KEY: &str = "Vela-Master-Wrap-v1";

const MAGIC_V1: &[u8; 8] = b"VELAKEY1";
/// v2: `VELAKEY2` · flags · DPAPI( [verificacao(16)] · chave ou TPM(chave) )
/// flags: bit 0 = TPM, bit 2 = tem verificacao da chave
const MAGIC_V2: &[u8; 8] = b"VELAKEY2";
const FLAG_TPM: u8 = 1;
const FLAG_CHECK: u8 = 4;

impl KeyStore for ProfileKeyStore {
    fn load_or_create(&self, entropy: &dyn Entropy) -> Result<MasterKey, PlatformError> {
        match fs::read(&self.path) {
            Ok(blob) => {
                let blob = Zeroizing::new(blob);
                let (k, migrate) = match self.decode(&blob) {
                    Ok(v) => v,
                    // perfil selado em outro TPM / por outro usuario: bloqueia e comeca do zero
                    Err(PlatformError::ForeignProfile) => {
                        self.quarantine()?;
                        return self.load_or_create(entropy);
                    }
                    Err(e) => return Err(e),
                };
                if migrate {
                    if let Ok(nb) = self.encode(&k[..]) {
                        let tmp = self.path.with_extension("key.tmp");
                        let _ = fs::remove_file(&tmp);
                        if write_private(&tmp, &nb).is_ok() {
                            let _ = fs::rename(&tmp, &self.path);
                        }
                    }
                }
                Ok(k)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let k = new_key(entropy)?;
                let blob = self.encode(&k[..])?;
                if let Some(dir) = self.path.parent() {
                    fs::create_dir_all(dir).map_err(|_| PlatformError::Io("criar diretorio do perfil"))?;
                }
                write_private(&self.path, &blob)?;
                Ok(k)
            }
            Err(_) => Err(PlatformError::Io("ler master.key")),
        }
    }
}

/// Grava um arquivo que so o usuario le (0600 no Unix).
pub fn write_private_file(path: &Path, data: &[u8]) -> Result<(), PlatformError> {
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    write_private(&tmp, data)?;
    fs::rename(&tmp, path).map_err(|_| PlatformError::Io("renomear arquivo do perfil"))
}

#[cfg(unix)]
fn write_private(path: &Path, data: &[u8]) -> Result<(), PlatformError> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f =
        fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).map_err(|_| PlatformError::Io("criar master.key"))?;
    f.write_all(data).map_err(|_| PlatformError::Io("gravar master.key"))
}

#[cfg(not(unix))]
fn write_private(path: &Path, data: &[u8]) -> Result<(), PlatformError> {
    use std::io::Write;
    let mut f = fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|_| PlatformError::Io("criar master.key"))?;
    f.write_all(data).map_err(|_| PlatformError::Io("gravar master.key"))
}

// ------------------------------------------------------------------ Windows: DPAPI
#[cfg(windows)]
mod dpapi {
    use crate::PlatformError;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
    use zeroize::Zeroizing;

    /// Entropia adicional: um blob da DPAPI de outro programa nao abre aqui.
    const APP_ENTROPY: &[u8] = b"Vela/master-key/v1";

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
    }

    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Zeroizing<Vec<u8>> {
        let v = core::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        core::ptr::write_bytes(out.pbData, 0, out.cbData as usize);
        LocalFree(out.pbData as _);
        Zeroizing::new(v)
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>, PlatformError> {
        let input = blob(data);
        let ent = blob(APP_ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: core::ptr::null_mut() };
        // SAFETY: ponteiros validos durante a chamada; a saida e liberada em `take`.
        let ok = unsafe {
            CryptProtectData(&input, core::ptr::null(), &ent, core::ptr::null(), core::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 {
            return Err(PlatformError::KeyStore("CryptProtectData falhou"));
        }
        Ok(unsafe { take(out) }.to_vec())
    }

    pub fn unprotect(data: &[u8]) -> Result<Zeroizing<Vec<u8>>, PlatformError> {
        let input = blob(data);
        let ent = blob(APP_ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: core::ptr::null_mut() };
        // SAFETY: idem.
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                core::ptr::null_mut(),
                &ent,
                core::ptr::null(),
                core::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            // outra conta do Windows ou outro PC
            return Err(PlatformError::ForeignProfile);
        }
        Ok(unsafe { take(out) })
    }
}

#[cfg(windows)]
fn os_protect(k: &[u8]) -> Result<Vec<u8>, PlatformError> {
    dpapi::protect(k)
}
#[cfg(windows)]
fn os_unprotect(b: &[u8]) -> Result<Zeroizing<Vec<u8>>, PlatformError> {
    dpapi::unprotect(b)
}

#[cfg(windows)]
use tpm::{available as tpm_available, unwrap as tpm_unwrap, wrap as tpm_wrap};

#[cfg(not(windows))]
fn tpm_available() -> bool {
    false
}
#[cfg(not(windows))]
fn tpm_wrap(_: &str, _: &[u8]) -> Option<Vec<u8>> {
    None
}
#[cfg(not(windows))]
fn tpm_unwrap(_: &str, _: &[u8]) -> Result<Zeroizing<Vec<u8>>, PlatformError> {
    // perfil selado no TPM de um Windows e aberto aqui
    Err(PlatformError::ForeignProfile)
}

/// Unix: sem TPM ainda, a chave e amarrada a esta maquina e a este usuario
/// (`/etc/machine-id` + UID). Nao e segredo contra quem esta na maquina
/// (por isso o arquivo e 0600), mas um perfil copiado para outro PC ou outra
/// conta nao abre: vira `ForeignProfile` e e bloqueado.
#[cfg(not(windows))]
mod machine_bind {
    use crate::PlatformError;
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};
    use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
    use zeroize::Zeroizing;

    const TAG: &[u8; 3] = b"MB1";

    fn binding_key() -> Zeroizing<[u8; 32]> {
        let mid =
            std::fs::read_to_string("/etc/machine-id").or_else(|_| std::fs::read_to_string("/var/lib/dbus/machine-id")).unwrap_or_default();
        // SAFETY: getuid nao falha.
        let uid = unsafe { libc::getuid() };
        let ikm = format!("{}|{uid}", mid.trim());
        let hk = hkdf::Hkdf::<sha2::Sha256>::new(Some(b"vela-machine-bind-v1"), ikm.as_bytes());
        let mut k = Zeroizing::new([0u8; 32]);
        hk.expand(b"master-key", &mut k[..]).expect("32 bytes");
        k
    }

    pub fn seal(data: &[u8]) -> Result<Vec<u8>, PlatformError> {
        let k = binding_key();
        let mut nonce = [0u8; 24];
        getrandom::getrandom(&mut nonce).map_err(|_| PlatformError::Entropy)?;
        let ct = XChaCha20Poly1305::new(Key::from_slice(&k[..]))
            .encrypt(XNonce::from_slice(&nonce), Payload { msg: data, aad: TAG })
            .map_err(|_| PlatformError::Corrupt)?;
        let mut out = TAG.to_vec();
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    pub fn open(b: &[u8]) -> Result<Zeroizing<Vec<u8>>, PlatformError> {
        if !b.starts_with(TAG) {
            // perfil antigo (sem vinculo): aceito uma vez e regravado vinculado
            return Ok(Zeroizing::new(b.to_vec()));
        }
        if b.len() < 3 + 24 + 16 {
            return Err(PlatformError::Corrupt);
        }
        let k = binding_key();
        XChaCha20Poly1305::new(Key::from_slice(&k[..]))
            .decrypt(XNonce::from_slice(&b[3..27]), Payload { msg: &b[27..], aad: TAG })
            .map(Zeroizing::new)
            .map_err(|_| PlatformError::ForeignProfile)
    }
}

#[cfg(not(windows))]
fn os_protect(k: &[u8]) -> Result<Vec<u8>, PlatformError> {
    machine_bind::seal(k)
}
#[cfg(not(windows))]
fn os_unprotect(b: &[u8]) -> Result<Zeroizing<Vec<u8>>, PlatformError> {
    machine_bind::open(b)
}

/// Servicos da plataforma; sem perfil, a chave e efemera (modo privado).
pub fn platform(profile: Option<&Path>) -> Platform {
    static CLOCK: StdClock = StdClock;
    static ENTROPY: OsEntropy = OsEntropy;
    static EPHEMERAL: crate::EphemeralKeyStore = crate::EphemeralKeyStore;
    let keys: &'static dyn KeyStore = match profile {
        Some(p) => Box::leak(Box::new(ProfileKeyStore::new(p))),
        None => &EPHEMERAL,
    };
    static SECRETS: crate::secmem::LockedMemory = crate::secmem::LockedMemory;
    Platform { clock: &CLOCK, entropy: &ENTROPY, keys, secrets: &SECRETS }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_roundtrip_in_profile() {
        let dir = std::env::temp_dir().join(format!("vela-key-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut ks = ProfileKeyStore::new(&dir);
        ks.tpm_key_name = format!("Vela-Test-{}", std::process::id());
        let a = ks.load_or_create(&OsEntropy).unwrap();
        let b = ks.load_or_create(&OsEntropy).unwrap();
        assert_eq!(&a[..], &b[..]);
        let on_disk = fs::read(dir.join("master.key")).unwrap();
        assert!(on_disk.starts_with(MAGIC_V2));
        if cfg!(windows) {
            // DPAPI (e TPM, se houver): a chave nao aparece em claro no arquivo
            assert!(!on_disk.windows(MASTER_KEY_LEN).any(|w| w == &a[..]));
            eprintln!("protecao da chave: {:?}", ks.protection());
        }
        ks.forget();
        let _ = fs::remove_dir_all(&dir);
    }

    /// Perfil levado para "outro PC": simulado com outra chave de TPM (o TPM
    /// de la tem a sua propria chave do Vela, que nao abre o que este selou).
    #[cfg(windows)]
    #[test]
    fn foreign_tpm_profile_is_locked_not_opened() {
        let dir = std::env::temp_dir().join(format!("vela-foreign-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut pc_a = ProfileKeyStore::new(&dir);
        pc_a.tpm_key_name = format!("Vela-Test-A-{}", std::process::id());
        let ka = pc_a.load_or_create(&OsEntropy).unwrap();
        if pc_a.protection() != Some("TPM + DPAPI") {
            eprintln!("sem TPM nesta maquina: teste pulado");
            pc_a.forget();
            return;
        }
        fs::write(dir.join("cookies.vela"), b"cookies-do-pc-a").unwrap();
        fs::write(dir.join("historico.vela"), b"historico-do-pc-a").unwrap();

        // "PC B": mesmo usuario do Windows (a DPAPI abre), mas outro TPM
        let mut pc_b = ProfileKeyStore::new(&dir);
        pc_b.tpm_key_name = format!("Vela-Test-B-{}", std::process::id());
        assert!(tpm::wrap(&pc_b.tpm_key_name, b"x").is_some(), "cria a chave do TPM de B");
        let kb = pc_b.load_or_create(&OsEntropy).unwrap();

        assert_ne!(&ka[..], &kb[..], "B nunca recebe a chave de A");
        let q = pc_b.quarantined().expect("perfil de A bloqueado");
        assert_eq!(fs::read(q.join("cookies.vela")).unwrap(), b"cookies-do-pc-a", "dados de A intactos, mas fora do perfil");
        assert!(q.join("historico.vela").exists() && q.join("master.key").exists());
        assert!(!dir.join("cookies.vela").exists(), "B comeca sem os cookies de A");
        assert_eq!(pc_b.protection(), Some("TPM + DPAPI"), "perfil novo preso ao TPM de B");

        pc_a.forget();
        pc_b.forget();
        let _ = fs::remove_dir_all(&dir);
    }

    /// Regressao: `forget()` de um perfil nao pode apagar a chave do TPM que
    /// e de todos os perfis do usuario (isso bloqueava o perfil real).
    #[cfg(windows)]
    #[test]
    fn forget_keeps_shared_tpm_key() {
        let Some(w) = tpm::wrap(DEFAULT_TPM_KEY, b"vela-teste") else {
            eprintln!("sem TPM: teste pulado");
            return;
        };
        let dir = std::env::temp_dir().join(format!("vela-forget-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        ProfileKeyStore::new(&dir).forget();
        assert_eq!(&tpm::unwrap(DEFAULT_TPM_KEY, &w).expect("a chave compartilhada continua no TPM")[..], b"vela-teste");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Perfil de outra conta do Windows (ou DPAPI de outro PC).
    #[test]
    fn foreign_user_profile_is_locked() {
        let dir = std::env::temp_dir().join(format!("vela-foreign-user-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut blob = MAGIC_V2.to_vec();
        blob.push(0);
        blob.extend_from_slice(&[0x55; 200]); // blob que esta conta nao abre
        fs::write(dir.join("master.key"), &blob).unwrap();
        fs::write(dir.join("cookies.vela"), b"de-outro").unwrap();
        let mut ks = ProfileKeyStore::new(&dir);
        ks.use_tpm = false;
        if cfg!(windows) {
            ks.load_or_create(&OsEntropy).unwrap();
            assert!(ks.quarantined().is_some());
            assert!(!dir.join("cookies.vela").exists());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrates_v1_key_files() {
        let dir = std::env::temp_dir().join(format!("vela-key-v1-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let k = [5u8; MASTER_KEY_LEN];
        let mut v1 = MAGIC_V1.to_vec();
        v1.extend_from_slice(&os_protect(&k).unwrap());
        fs::write(dir.join("master.key"), &v1).unwrap();
        let mut ks = ProfileKeyStore::new(&dir);
        ks.use_tpm = false;
        assert_eq!(&ks.load_or_create(&OsEntropy).unwrap()[..], &k[..]);
        assert!(fs::read(dir.join("master.key")).unwrap().starts_with(MAGIC_V2), "regravado no formato novo");
        assert_eq!(&ks.load_or_create(&OsEntropy).unwrap()[..], &k[..]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clock_is_sane() {
        assert!(StdClock.unix_time() > 1_700_000_000);
    }
}
