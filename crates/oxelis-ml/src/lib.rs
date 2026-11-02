//! The inference engine behind `oxelis.ml`: ONNX Runtime, loaded from a library file when the first
//! plugin asks for a model. Sessions live as long as the process.

use ort::session::Session;
use ort::value::{DynValue, Tensor as OrtTensor, ValueType};
use oxelis_plugins::ml::{Ml, ModelInfo, Tensor};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct Ort {
    env: std::sync::Arc<ort::environment::Environment>,
    sessions: Mutex<Vec<Session>>,
}

impl Ort {
    /// `lib` is `onnxruntime.dll` / `libonnxruntime.so`.
    pub fn new(lib: &Path) -> Result<Ort, String> {
        let env = oxelis_ort::environment(lib)?;
        Ok(Ort { env, sessions: Mutex::new(Vec::new()) })
    }
}

/// Where an app finds the ONNX Runtime library: the OCR model pack's, else one next to `exe_dir`.
pub fn find_runtime(plugins_root: &Path, exe_dir: &Path) -> Option<PathBuf> {
    let from_pack = oxelis_plugins::ocr_packs(plugins_root).into_iter().find_map(|p| p.runtime);
    from_pack.or_else(|| Some(exe_dir.join(if cfg!(windows) { "onnxruntime.dll" } else { "libonnxruntime.so" }))).filter(|p| p.is_file())
}

/// The engine, started when the first plugin loads a model, so apps that never run one never load
/// the ONNX Runtime library for it.
pub struct LazyOrt {
    plugins_root: PathBuf,
    exe_dir: PathBuf,
    inner: Mutex<Option<Result<std::sync::Arc<Ort>, String>>>,
}

impl LazyOrt {
    pub fn new(plugins_root: PathBuf, exe_dir: PathBuf) -> LazyOrt {
        LazyOrt { plugins_root, exe_dir, inner: Mutex::new(None) }
    }

    fn engine(&self) -> Result<std::sync::Arc<Ort>, String> {
        let mut slot = self.inner.lock().map_err(|_| "poisoned")?;
        slot.get_or_insert_with(|| {
            let lib = find_runtime(&self.plugins_root, &self.exe_dir).ok_or("no ONNX Runtime library found: install the paddleocr plugin (it carries onnxruntime.dll)")?;
            Ort::new(&lib).map(std::sync::Arc::new)
        })
        .clone()
    }
}

impl Ml for LazyOrt {
    fn load(&self, path: &Path) -> Result<ModelInfo, String> {
        self.engine()?.load(path)
    }

    fn run(&self, id: u32, feeds: &[(String, Tensor)], wanted: &[String]) -> Result<Vec<(String, Tensor)>, String> {
        self.engine()?.run(id, feeds, wanted)
    }
}

fn to_ort(t: &Tensor) -> Result<DynValue, String> {
    let shape: Vec<i64> = t.shape.iter().map(|&d| d as i64).collect();
    let e = |e: ort::Error| e.to_string();
    Ok(match t.dtype.as_str() {
        "float32" => OrtTensor::from_array((shape, t.data.iter().map(|&v| v as f32).collect::<Vec<_>>())).map_err(e)?.into_dyn(),
        "int64" => OrtTensor::from_array((shape, t.data.iter().map(|&v| v as i64).collect::<Vec<_>>())).map_err(e)?.into_dyn(),
        "int32" => OrtTensor::from_array((shape, t.data.iter().map(|&v| v as i32).collect::<Vec<_>>())).map_err(e)?.into_dyn(),
        "uint8" => OrtTensor::from_array((shape, t.data.iter().map(|&v| v as u8).collect::<Vec<_>>())).map_err(e)?.into_dyn(),
        "bool" => OrtTensor::from_array((shape, t.data.iter().map(|&v| v != 0.0).collect::<Vec<_>>())).map_err(e)?.into_dyn(),
        other => return Err(format!("dtype {other} is not supported")),
    })
}

fn from_ort(v: &DynValue) -> Result<Tensor, String> {
    let ValueType::Tensor { ty, .. } = v.dtype() else { return Err("the model returned something that is not a tensor".into()) };
    let e = |e: ort::Error| e.to_string();
    use ort::value::TensorElementType as E;
    let (dtype, shape, data): (&str, Vec<usize>, Vec<f64>) = match ty {
        E::Float32 => {
            let (s, d) = v.try_extract_tensor::<f32>().map_err(e)?;
            ("float32", s.iter().map(|&x| x as usize).collect(), d.iter().map(|&x| x as f64).collect())
        }
        E::Int64 => {
            let (s, d) = v.try_extract_tensor::<i64>().map_err(e)?;
            ("int64", s.iter().map(|&x| x as usize).collect(), d.iter().map(|&x| x as f64).collect())
        }
        E::Int32 => {
            let (s, d) = v.try_extract_tensor::<i32>().map_err(e)?;
            ("int32", s.iter().map(|&x| x as usize).collect(), d.iter().map(|&x| x as f64).collect())
        }
        E::Uint8 => {
            let (s, d) = v.try_extract_tensor::<u8>().map_err(e)?;
            ("uint8", s.iter().map(|&x| x as usize).collect(), d.iter().map(|&x| x as f64).collect())
        }
        E::Bool => {
            let (s, d) = v.try_extract_tensor::<bool>().map_err(e)?;
            ("bool", s.iter().map(|&x| x as usize).collect(), d.iter().map(|&x| x as u8 as f64).collect())
        }
        other => return Err(format!("the model returned {other:?}, which plugins cannot read yet")),
    };
    Ok(Tensor { dtype: dtype.to_string(), shape, data })
}

impl Ml for Ort {
    fn load(&self, path: &Path) -> Result<ModelInfo, String> {
        let ctx = |e: String| format!("cannot load model {}: {e}", path.display());
        let session = Session::builder(&*self.env).map_err(|e| ctx(e.to_string()))?.commit_from_file(path).map_err(|e| ctx(e.to_string()))?;
        let inputs = session.inputs().iter().map(|i| i.name().to_string()).collect();
        let outputs = session.outputs().iter().map(|o| o.name().to_string()).collect();
        let mut all = self.sessions.lock().map_err(|_| "poisoned")?;
        all.push(session);
        Ok(ModelInfo { id: all.len() as u32 - 1, inputs, outputs })
    }

    fn run(&self, id: u32, feeds: &[(String, Tensor)], wanted: &[String]) -> Result<Vec<(String, Tensor)>, String> {
        let mut all = self.sessions.lock().map_err(|_| "poisoned")?;
        let session = all.get_mut(id as usize).ok_or("no such model")?;
        let inputs: Vec<(String, DynValue)> = feeds.iter().map(|(k, t)| to_ort(t).map(|v| (k.clone(), v))).collect::<Result<_, _>>()?;
        let outputs = session.run(inputs).map_err(|e| format!("model failed: {e}"))?;
        let mut result = Vec::new();
        for (name, value) in outputs.iter() {
            if wanted.is_empty() || wanted.iter().any(|w| w == name) {
                result.push((name.to_string(), from_ort(&value)?));
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lib() -> Option<PathBuf> {
        std::env::var_os("OXELIS_ORT_LIB").map(PathBuf::from).filter(|p| p.is_file())
    }

    fn data(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)
    }

    #[test]
    fn real_models_run_with_float_and_integer_tensors() {
        let Some(lib) = lib() else {
            eprintln!("OXELIS_ORT_LIB not set: skipping");
            return;
        };
        let ort = Ort::new(&lib).unwrap();
        let f = ort.load(&data("double_f32.onnx")).unwrap();
        assert_eq!((f.inputs.clone(), f.outputs.clone()), (vec!["x".to_string()], vec!["y".to_string()]));
        let out = ort.run(f.id, &[("x".into(), Tensor { dtype: "float32".into(), shape: vec![3], data: vec![1.5, -2.0, 0.25] })], &[]).unwrap();
        assert_eq!(out[0].0, "y");
        assert_eq!(out[0].1, Tensor { dtype: "float32".into(), shape: vec![3], data: vec![3.0, -4.0, 0.5] });
        let i = ort.load(&data("double_i64.onnx")).unwrap();
        assert_ne!(i.id, f.id);
        let out = ort.run(i.id, &[("x".into(), Tensor { dtype: "int64".into(), shape: vec![2], data: vec![21.0, 100000.0] })], &["y".to_string()]).unwrap();
        assert_eq!(out[0].1.data, vec![42.0, 200000.0]);
        // wrong dtype / unknown input / missing file are errors, not crashes
        assert!(ort.run(i.id, &[("x".into(), Tensor { dtype: "float32".into(), shape: vec![1], data: vec![1.0] })], &[]).is_err());
        assert!(ort.run(i.id, &[("nope".into(), Tensor { dtype: "int64".into(), shape: vec![1], data: vec![1.0] })], &[]).is_err());
        assert!(ort.load(&data("missing.onnx")).is_err());
        assert!(ort.run(99, &[], &[]).is_err());
    }

    #[test]
    fn two_engines_in_one_process_share_the_environment() {
        // the OCR engine and the plugin engine both start ONNX Runtime; the second used to fail with
        // "only one environment is allowed per process"
        let Some(lib) = lib() else { return };
        let a = Ort::new(&lib).unwrap();
        let b = Ort::new(&lib).unwrap();
        let ma = a.load(&data("double_f32.onnx")).unwrap();
        let mb = b.load(&data("double_i64.onnx")).unwrap();
        let x = |d: &str, v: f64| [("x".to_string(), Tensor { dtype: d.into(), shape: vec![1], data: vec![v] })];
        assert_eq!(a.run(ma.id, &x("float32", 2.0), &[]).unwrap()[0].1.data, vec![4.0]);
        assert_eq!(b.run(mb.id, &x("int64", 5.0), &[]).unwrap()[0].1.data, vec![10.0]);
    }

    #[test]
    fn the_lazy_engine_reports_a_missing_runtime_clearly() {
        let none = LazyOrt::new(std::env::temp_dir().join("oxelis-no-plugins-here"), std::env::temp_dir().join("oxelis-no-exe-dir"));
        assert!(none.load(&data("double_f32.onnx")).unwrap_err().contains("no ONNX Runtime"));
        // and it says the same again, without trying anything new
        assert!(none.run(0, &[], &[]).unwrap_err().contains("no ONNX Runtime"));
    }
}
