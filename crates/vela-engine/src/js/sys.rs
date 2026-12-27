//! Declaracoes do QuickJS usadas pelo motor (escritas a mao: so o que o
//! `js` precisa). JSValue e a representacao de 64 bits sem NaN-boxing:
//! { union de 8 bytes, tag de 64 bits }.
#![allow(non_camel_case_types, dead_code)]

use std::ffi::{c_char, c_int, c_void};

#[repr(C)]
pub struct JSRuntime {
    _p: [u8; 0],
}
#[repr(C)]
pub struct JSContext {
    _p: [u8; 0],
}
#[repr(C)]
pub struct JSModuleDef {
    _p: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union JSValueUnion {
    pub int32: i32,
    pub float64: f64,
    pub ptr: *mut c_void,
    pub i64: i64,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct JSValue {
    pub u: JSValueUnion,
    pub tag: i64,
}

pub const TAG_STRING: i64 = -7;
pub const TAG_OBJECT: i64 = -1;
pub const TAG_INT: i64 = 0;
pub const TAG_BOOL: i64 = 1;
pub const TAG_NULL: i64 = 2;
pub const TAG_UNDEFINED: i64 = 3;
pub const TAG_EXCEPTION: i64 = 6;

impl JSValue {
    pub const fn mk(tag: i64, v: i32) -> JSValue {
        JSValue { u: JSValueUnion { i64: v as i64 }, tag }
    }
    pub fn is_exception(&self) -> bool {
        self.tag == TAG_EXCEPTION
    }
    pub fn is_undefined(&self) -> bool {
        self.tag == TAG_UNDEFINED
    }
    pub fn is_object(&self) -> bool {
        self.tag == TAG_OBJECT
    }
    pub fn is_string(&self) -> bool {
        self.tag == TAG_STRING
    }
}
pub const UNDEFINED: JSValue = JSValue::mk(TAG_UNDEFINED, 0);
pub const NULL: JSValue = JSValue::mk(TAG_NULL, 0);
pub const EXCEPTION: JSValue = JSValue::mk(TAG_EXCEPTION, 0);
pub fn int(v: i32) -> JSValue {
    JSValue::mk(TAG_INT, v)
}
pub fn boolean(v: bool) -> JSValue {
    JSValue::mk(TAG_BOOL, v as i32)
}

pub const EVAL_TYPE_GLOBAL: c_int = 0;
pub const EVAL_TYPE_MODULE: c_int = 1;
pub const EVAL_FLAG_COMPILE_ONLY: c_int = 1 << 5;
pub const PROMISE_REJECTED: c_int = 2;

pub type JSCFunction = unsafe extern "C" fn(*mut JSContext, JSValue, c_int, *mut JSValue) -> JSValue;
pub type JSInterruptHandler = unsafe extern "C" fn(*mut JSRuntime, *mut c_void) -> c_int;
pub type JSModuleNormalizeFunc = unsafe extern "C" fn(*mut JSContext, *const c_char, *const c_char, *mut c_void) -> *mut c_char;
pub type JSModuleLoaderFunc = unsafe extern "C" fn(*mut JSContext, *const c_char, *mut c_void) -> *mut JSModuleDef;
pub type JSHostPromiseRejectionTracker = unsafe extern "C" fn(*mut JSContext, JSValue, JSValue, c_int, *mut c_void);

extern "C" {
    pub fn JS_NewRuntime() -> *mut JSRuntime;
    pub fn JS_FreeRuntime(rt: *mut JSRuntime);
    pub fn JS_NewContext(rt: *mut JSRuntime) -> *mut JSContext;
    pub fn JS_FreeContext(c: *mut JSContext);
    pub fn JS_SetMemoryLimit(rt: *mut JSRuntime, limit: usize);
    pub fn JS_SetMaxStackSize(rt: *mut JSRuntime, size: usize);
    pub fn JS_UpdateStackTop(rt: *mut JSRuntime);
    pub fn JS_SetInterruptHandler(rt: *mut JSRuntime, cb: Option<JSInterruptHandler>, opaque: *mut c_void);
    pub fn JS_SetModuleLoaderFunc(
        rt: *mut JSRuntime,
        norm: Option<JSModuleNormalizeFunc>,
        load: Option<JSModuleLoaderFunc>,
        opaque: *mut c_void,
    );
    pub fn JS_SetHostPromiseRejectionTracker(rt: *mut JSRuntime, cb: Option<JSHostPromiseRejectionTracker>, opaque: *mut c_void);
    pub fn JS_SetContextOpaque(c: *mut JSContext, p: *mut c_void);
    pub fn JS_GetContextOpaque(c: *mut JSContext) -> *mut c_void;
    pub fn JS_GetRuntime(c: *mut JSContext) -> *mut JSRuntime;
    pub fn JS_Eval(c: *mut JSContext, input: *const c_char, len: usize, filename: *const c_char, flags: c_int) -> JSValue;
    pub fn JS_EvalFunction(c: *mut JSContext, f: JSValue) -> JSValue;
    pub fn JS_GetException(c: *mut JSContext) -> JSValue;
    pub fn JS_HasException(c: *mut JSContext) -> c_int;
    pub fn JS_GetGlobalObject(c: *mut JSContext) -> JSValue;
    pub fn JS_GetPropertyStr(c: *mut JSContext, obj: JSValue, prop: *const c_char) -> JSValue;
    pub fn JS_SetPropertyStr(c: *mut JSContext, obj: JSValue, prop: *const c_char, v: JSValue) -> c_int;
    pub fn JS_SetPropertyUint32(c: *mut JSContext, obj: JSValue, idx: u32, v: JSValue) -> c_int;
    pub fn JS_NewObject(c: *mut JSContext) -> JSValue;
    pub fn JS_NewArray(c: *mut JSContext) -> JSValue;
    pub fn JS_NewStringLen(c: *mut JSContext, s: *const c_char, len: usize) -> JSValue;
    pub fn JS_ToCStringLen2(c: *mut JSContext, plen: *mut usize, v: JSValue, cesu8: c_int) -> *const c_char;
    pub fn JS_FreeCString(c: *mut JSContext, p: *const c_char);
    pub fn JS_ToInt32(c: *mut JSContext, out: *mut i32, v: JSValue) -> c_int;
    pub fn JS_ToInt64(c: *mut JSContext, out: *mut i64, v: JSValue) -> c_int;
    pub fn JS_ToFloat64(c: *mut JSContext, out: *mut f64, v: JSValue) -> c_int;
    pub fn JS_ToBool(c: *mut JSContext, v: JSValue) -> c_int;
    pub fn JS_IsFunction(c: *mut JSContext, v: JSValue) -> c_int;
    pub fn JS_Call(c: *mut JSContext, f: JSValue, this: JSValue, argc: c_int, argv: *mut JSValue) -> JSValue;
    pub fn JS_GetImportMeta(c: *mut JSContext, m: *mut JSModuleDef) -> JSValue;
    pub fn JS_PromiseState(c: *mut JSContext, p: JSValue) -> c_int;
    pub fn JS_PromiseResult(c: *mut JSContext, p: JSValue) -> JSValue;
    pub fn JS_Throw(c: *mut JSContext, v: JSValue) -> JSValue;
    pub fn JS_IsJobPending(rt: *mut JSRuntime) -> c_int;
    pub fn JS_ExecutePendingJob(rt: *mut JSRuntime, pctx: *mut *mut JSContext) -> c_int;
    pub fn js_strdup(c: *mut JSContext, s: *const c_char) -> *mut c_char;

    pub fn vq_free(c: *mut JSContext, v: JSValue);
    pub fn vq_dup(c: *mut JSContext, v: JSValue) -> JSValue;
    pub fn vq_int64(c: *mut JSContext, v: i64) -> JSValue;
    pub fn vq_float64(c: *mut JSContext, v: f64) -> JSValue;
    pub fn vq_throw_type(c: *mut JSContext, msg: *const c_char) -> JSValue;
    pub fn vq_throw_ref(c: *mut JSContext, msg: *const c_char) -> JSValue;
    pub fn vq_ptr(v: JSValue) -> *mut c_void;
    pub fn vq_tag(v: JSValue) -> c_int;
    pub fn vq_cfunc(c: *mut JSContext, f: JSCFunction, name: *const c_char, n: c_int) -> JSValue;
    pub fn vq_sizeof_value() -> usize;
}
