/* qjs_shim.c — as funcoes "static inline" e variadicas do quickjs.h, como
 * simbolos normais para os bindings Rust (src/js/sys.rs). E o unico C do
 * motor alem do proprio QuickJS. */
#include "quickjs.h"

void vq_free(JSContext* c, JSValue v){ JS_FreeValue(c, v); }
JSValue vq_dup(JSContext* c, JSValue v){ return JS_DupValue(c, v); }
JSValue vq_int64(JSContext* c, int64_t v){ return JS_NewInt64(c, v); }
JSValue vq_float64(JSContext* c, double v){ return JS_NewFloat64(c, v); }
JSValue vq_throw_type(JSContext* c, const char* msg){ return JS_ThrowTypeError(c, "%s", msg); }
JSValue vq_throw_ref(JSContext* c, const char* msg){ return JS_ThrowReferenceError(c, "%s", msg); }
void* vq_ptr(JSValue v){ return JS_VALUE_GET_PTR(v); }
int vq_tag(JSValue v){ return JS_VALUE_GET_TAG(v); }
JSValue vq_cfunc(JSContext* c, JSCFunction* f, const char* name, int n){ return JS_NewCFunction(c, f, name, n); }
size_t vq_sizeof_value(void){ return sizeof(JSValue); }
