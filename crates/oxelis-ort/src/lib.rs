//! ONNX Runtime allows one environment per process. The OCR engine and the models of plugins
//! (`oxelis.ml`) both need it, so both ask here: the first call loads the library and creates the
//! environment, later calls get the same one. A failed start is not remembered, so installing the
//! library and trying again works without restarting.

use ort::environment::Environment;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

static ENV: Mutex<Option<(PathBuf, Arc<Environment>)>> = Mutex::new(None);

/// The process-wide environment, created from the runtime library `lib` on first use.
pub fn environment(lib: &Path) -> Result<Arc<Environment>, String> {
    let mut slot = ENV.lock().map_err(|_| "ONNX Runtime state is poisoned".to_string())?;
    if let Some((_, env)) = slot.as_ref() {
        return Ok(env.clone());
    }
    let env = ort::init_from(lib)
        .map_err(|e| format!("cannot load ONNX Runtime {}: {e}", lib.display()))?
        .with_name("oxelis")
        .build()
        .map_err(|e| format!("cannot start ONNX Runtime: {e}"))?;
    let env = Arc::new(env);
    *slot = Some((lib.to_path_buf(), env.clone()));
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_request_gets_the_same_environment_instead_of_an_error() {
        let Some(lib) = std::env::var_os("OXELIS_ORT_LIB").map(PathBuf::from).filter(|p| p.is_file()) else {
            eprintln!("OXELIS_ORT_LIB not set: skipping");
            return;
        };
        let a = environment(&lib).unwrap();
        let b = environment(&lib).unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        // the OCR engine and a plugin both asking (even with another path) must not fail
        let c = environment(Path::new("/does/not/matter")).unwrap();
        assert!(Arc::ptr_eq(&a, &c));
    }

    #[test]
    fn a_missing_library_is_an_error_that_can_be_retried() {
        // runs in its own process state only when no test created the environment first
        if ENV.lock().map(|s| s.is_some()).unwrap_or(true) {
            return;
        }
        assert!(environment(Path::new("/no/such/libonnxruntime.so")).is_err());
        assert!(environment(Path::new("/no/such/libonnxruntime.so")).is_err());
    }
}
