//! The smallest possible ONNX Runtime binding: one session, one float input,
//! one float output. Lake already links ONNX Runtime through sherpa-onnx (as a
//! static library on desktop), so this calls that same runtime through its C
//! API instead of shipping a second copy. Only the entries below are used;
//! their positions in `OrtApi` are fixed by ONNX Runtime's ABI promise (new
//! entries are only ever appended).
use std::ffi::{c_char, c_void, CStr};
use std::ptr;

use anyhow::{anyhow, bail, Result};

/// Oldest C API version Lake asks for (ONNX Runtime 1.16, Sept 2023).
const ORT_API_VERSION: u32 = 16;

// Positions in `struct OrtApi` (onnxruntime_c_api.h).
const GET_ERROR_MESSAGE: usize = 2;
const CREATE_ENV: usize = 3;
const CREATE_SESSION_FROM_ARRAY: usize = 8;
const RUN: usize = 9;
const CREATE_SESSION_OPTIONS: usize = 10;
const SET_GRAPH_OPT_LEVEL: usize = 23;
const SET_INTRA_OP_THREADS: usize = 24;
const SET_INTER_OP_THREADS: usize = 25;
const CREATE_TENSOR_WITH_DATA: usize = 49;
const GET_TENSOR_MUTABLE_DATA: usize = 51;
const GET_DIMENSIONS_COUNT: usize = 61;
const GET_DIMENSIONS: usize = 62;
const GET_TENSOR_TYPE_AND_SHAPE: usize = 65;
const CREATE_CPU_MEMORY_INFO: usize = 69;
const RELEASE_ENV: usize = 92;
const RELEASE_STATUS: usize = 93;
const RELEASE_MEMORY_INFO: usize = 94;
const RELEASE_SESSION: usize = 95;
const RELEASE_VALUE: usize = 96;
const RELEASE_TYPE_AND_SHAPE: usize = 99;
const RELEASE_SESSION_OPTIONS: usize = 100;

const LOGGING_LEVEL_ERROR: i32 = 3;
const ORT_ENABLE_ALL: i32 = 99;
const DEVICE_ALLOCATOR: i32 = 0; // OrtDeviceAllocator
const MEM_TYPE_DEFAULT: i32 = 0;
const ELEMENT_FLOAT: i32 = 1;

type Status = *mut c_void;

#[repr(C)]
struct OrtApiBase {
    get_api: unsafe extern "C" fn(version: u32) -> *const *const c_void,
    get_version_string: unsafe extern "C" fn() -> *const c_char,
}

extern "C" {
    fn OrtGetApiBase() -> *const OrtApiBase;
}

/// The function table.
#[derive(Clone, Copy)]
struct Api(*const *const c_void);

// The table is immutable and ONNX Runtime's API is thread safe.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

impl Api {
    fn get() -> Result<Api> {
        unsafe {
            let base = OrtGetApiBase();
            if base.is_null() {
                bail!("ONNX Runtime is not available");
            }
            let api = ((*base).get_api)(ORT_API_VERSION);
            if api.is_null() {
                let v = CStr::from_ptr(((*base).get_version_string)()).to_string_lossy();
                bail!("ONNX Runtime {v} does not offer C API version {ORT_API_VERSION}");
            }
            Ok(Api(api))
        }
    }

    /// The function at `index`, as `F`.
    unsafe fn f<F: Copy>(&self, index: usize) -> F {
        let p = *self.0.add(index);
        debug_assert!(!p.is_null());
        std::mem::transmute_copy::<*const c_void, F>(&p)
    }

    fn check(&self, status: Status) -> Result<()> {
        if status.is_null() {
            return Ok(());
        }
        unsafe {
            let msg: unsafe extern "C" fn(Status) -> *const c_char = self.f(GET_ERROR_MESSAGE);
            let text = CStr::from_ptr(msg(status)).to_string_lossy().into_owned();
            let release: unsafe extern "C" fn(Status) = self.f(RELEASE_STATUS);
            release(status);
            Err(anyhow!("ONNX Runtime: {text}"))
        }
    }
}

/// A loaded model with one float input and one float output.
pub struct Session {
    api: Api,
    env: *mut c_void,
    session: *mut c_void,
    memory: *mut c_void,
    input: std::ffi::CString,
    output: std::ffi::CString,
}

// ONNX Runtime sessions may be run from several threads at once.
unsafe impl Send for Session {}
unsafe impl Sync for Session {}

impl Session {
    /// `model` is the .onnx file's bytes.
    pub fn new(model: &[u8], input: &str, output: &str, threads: usize) -> Result<Session> {
        let api = Api::get()?;
        let mut s = Session {
            api,
            env: ptr::null_mut(),
            session: ptr::null_mut(),
            memory: ptr::null_mut(),
            input: std::ffi::CString::new(input)?,
            output: std::ffi::CString::new(output)?,
        };
        unsafe {
            type CreateEnv = unsafe extern "C" fn(i32, *const c_char, *mut *mut c_void) -> Status;
            let create_env: CreateEnv = api.f(CREATE_ENV);
            api.check(create_env(
                LOGGING_LEVEL_ERROR,
                c"lake".as_ptr(),
                &mut s.env,
            ))?;

            type CreateOpts = unsafe extern "C" fn(*mut *mut c_void) -> Status;
            let mut opts = ptr::null_mut();
            api.check((api.f::<CreateOpts>(CREATE_SESSION_OPTIONS))(&mut opts))?;
            let release_opts: unsafe extern "C" fn(*mut c_void) = api.f(RELEASE_SESSION_OPTIONS);
            let configured = (|| -> Result<()> {
                type SetInt = unsafe extern "C" fn(*mut c_void, i32) -> Status;
                api.check((api.f::<SetInt>(SET_INTRA_OP_THREADS))(
                    opts,
                    threads.max(1) as i32,
                ))?;
                api.check((api.f::<SetInt>(SET_INTER_OP_THREADS))(opts, 1))?;
                api.check((api.f::<SetInt>(SET_GRAPH_OPT_LEVEL))(opts, ORT_ENABLE_ALL))?;
                type FromArray = unsafe extern "C" fn(
                    *mut c_void,
                    *const c_void,
                    usize,
                    *mut c_void,
                    *mut *mut c_void,
                ) -> Status;
                api.check((api.f::<FromArray>(CREATE_SESSION_FROM_ARRAY))(
                    s.env,
                    model.as_ptr() as *const c_void,
                    model.len(),
                    opts,
                    &mut s.session,
                ))
            })();
            release_opts(opts);
            configured?;

            type CpuInfo = unsafe extern "C" fn(i32, i32, *mut *mut c_void) -> Status;
            api.check((api.f::<CpuInfo>(CREATE_CPU_MEMORY_INFO))(
                DEVICE_ALLOCATOR,
                MEM_TYPE_DEFAULT,
                &mut s.memory,
            ))?;
        }
        Ok(s)
    }

    /// Runs the model on `data` shaped `shape`; returns the output and its shape.
    pub fn run(&self, data: &[f32], shape: &[i64]) -> Result<(Vec<f32>, Vec<i64>)> {
        let n: i64 = shape.iter().product();
        if n as usize != data.len() {
            bail!(
                "input has {} values, shape {:?} needs {n}",
                data.len(),
                shape
            );
        }
        let api = self.api;
        unsafe {
            type CreateTensor = unsafe extern "C" fn(
                *const c_void,
                *mut c_void,
                usize,
                *const i64,
                usize,
                i32,
                *mut *mut c_void,
            ) -> Status;
            let release_value: unsafe extern "C" fn(*mut c_void) = api.f(RELEASE_VALUE);
            let mut input = ptr::null_mut();
            // ONNX Runtime does not write to an input tensor.
            api.check((api.f::<CreateTensor>(CREATE_TENSOR_WITH_DATA))(
                self.memory,
                data.as_ptr() as *mut c_void,
                std::mem::size_of_val(data),
                shape.as_ptr(),
                shape.len(),
                ELEMENT_FLOAT,
                &mut input,
            ))?;
            type Run = unsafe extern "C" fn(
                *mut c_void,
                *const c_void,
                *const *const c_char,
                *const *const c_void,
                usize,
                *const *const c_char,
                usize,
                *mut *mut c_void,
            ) -> Status;
            let in_names = [self.input.as_ptr()];
            let out_names = [self.output.as_ptr()];
            let inputs = [input as *const c_void];
            let mut output = ptr::null_mut();
            let ran = api.check((api.f::<Run>(RUN))(
                self.session,
                ptr::null(),
                in_names.as_ptr(),
                inputs.as_ptr(),
                1,
                out_names.as_ptr(),
                1,
                &mut output,
            ));
            release_value(input);
            ran?;
            let result = (|| -> Result<(Vec<f32>, Vec<i64>)> {
                type TypeShape = unsafe extern "C" fn(*const c_void, *mut *mut c_void) -> Status;
                let mut info = ptr::null_mut();
                api.check((api.f::<TypeShape>(GET_TENSOR_TYPE_AND_SHAPE))(
                    output, &mut info,
                ))?;
                let release_info: unsafe extern "C" fn(*mut c_void) = api.f(RELEASE_TYPE_AND_SHAPE);
                type DimCount = unsafe extern "C" fn(*const c_void, *mut usize) -> Status;
                type Dims = unsafe extern "C" fn(*const c_void, *mut i64, usize) -> Status;
                let mut nd = 0usize;
                let got = api
                    .check((api.f::<DimCount>(GET_DIMENSIONS_COUNT))(info, &mut nd))
                    .and_then(|_| {
                        let mut dims = vec![0i64; nd];
                        api.check((api.f::<Dims>(GET_DIMENSIONS))(info, dims.as_mut_ptr(), nd))
                            .map(|_| dims)
                    });
                release_info(info);
                let dims = got?;
                type Data = unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status;
                let mut p = ptr::null_mut();
                api.check((api.f::<Data>(GET_TENSOR_MUTABLE_DATA))(output, &mut p))?;
                let len: i64 = dims.iter().product();
                let out = std::slice::from_raw_parts(p as *const f32, len.max(0) as usize).to_vec();
                Ok((out, dims))
            })();
            release_value(output);
            result
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            if !self.memory.is_null() {
                (self
                    .api
                    .f::<unsafe extern "C" fn(*mut c_void)>(RELEASE_MEMORY_INFO))(
                    self.memory
                );
            }
            if !self.session.is_null() {
                (self
                    .api
                    .f::<unsafe extern "C" fn(*mut c_void)>(RELEASE_SESSION))(
                    self.session
                );
            }
            if !self.env.is_null() {
                (self.api.f::<unsafe extern "C" fn(*mut c_void)>(RELEASE_ENV))(self.env);
            }
        }
    }
}
