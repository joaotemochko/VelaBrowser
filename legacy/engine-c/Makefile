# Motor C legado do Vela (Pulsar OS).
#
#   make PULSAR_SDK=/caminho/do/pulsar/userspace
#
# Precisa de:
#   - PULSAR_SDK: pulsar.h, a libc do userspace e crt0 do Pulsar OS
#   - third_party/: BearSSL, QuickJS, stb_image, stb_truetype, nanosvg
#     (ver third_party/README.md)
#   - o nucleo Rust: `cargo pulsar` na raiz do repositorio gera
#     target/x86_64-unknown-none/release/libvela_core.a
#
# Os flags abaixo espelham o binario original (ELF estatico em 0x14000000,
# sem SSE); ajuste-os ao toolchain do Pulsar se divergirem.

PULSAR_SDK ?= ../../../pulsar/userspace
TP         ?= third_party
ROOT       := ../..
CORE_LIB   := $(ROOT)/target/x86_64-unknown-none/release/libvela_core.a
CORE_INC   := $(ROOT)/crates/vela-ffi/include

CC      ?= gcc
CFLAGS  ?= -O2 -std=gnu11 -ffreestanding -fno-stack-protector -fno-pie -mno-red-zone \
           -mgeneral-regs-only -Wall -Wno-unused-function
CPPFLAGS += -Iinclude -I$(CORE_INC) -I$(PULSAR_SDK)/include \
            -I$(TP)/bearssl/inc -I$(TP)/quickjs -I$(TP)/stb -I$(TP)/nanosvg
LDFLAGS ?= -nostdlib -static -no-pie -T link/pulsar.ld
LDLIBS  ?= $(CORE_LIB) -L$(PULSAR_SDK)/lib -L$(TP)/bearssl/build -L$(TP)/quickjs \
           -lquickjs -lbearssl -lc -lgcc

BUILD := build
SRCS  := $(wildcard src/*/*.c) generated/certs.c
OBJS  := $(patsubst %.c,$(BUILD)/%.o,$(SRCS)) $(BUILD)/prelude_js.o

.PHONY: all clean core
all: $(BUILD)/vela

core:
	cd $(ROOT) && cargo pulsar

$(CORE_LIB): core

$(BUILD)/vela: $(OBJS) $(CORE_LIB)
	$(CC) $(LDFLAGS) -o $@ $(PULSAR_SDK)/lib/crt0.o $(OBJS) $(LDLIBS)

$(BUILD)/%.o: %.c include/vela.h $(CORE_INC)/vela_core.h
	@mkdir -p $(dir $@)
	$(CC) $(CPPFLAGS) $(CFLAGS) -c $< -o $@

# prelude.js embutido, terminado em NUL (JS_Eval exige)
$(BUILD)/prelude_js.c: src/js/prelude.js
	@mkdir -p $(BUILD)
	cp $< $(BUILD)/prelude.js && printf '\0' >> $(BUILD)/prelude.js
	cd $(BUILD) && xxd -i prelude.js > prelude_js.c
	sed -i 's/unsigned char prelude_js\[\]/const unsigned char vela_prelude[]/; s/unsigned int prelude_js_len = \([0-9]*\);/const unsigned int vela_prelude_len = \1 - 1;/' $@

$(BUILD)/prelude_js.o: $(BUILD)/prelude_js.c
	$(CC) $(CFLAGS) -c $< -o $@

clean:
	rm -rf $(BUILD)
