//! `oxelis.ml`: a plugin may ship ONNX models and run them. The host does the inference (the
//! plugin's JavaScript only prepares inputs and reads outputs), so a translation or OCR engine
//! can be a plugin without the app knowing its model family. This module holds what the plugin
//! host needs (the tensor type and the backend trait); the ONNX Runtime backend is the `oxelis-ml`
//! crate, injected by the app, so this crate stays free of native libraries.

use serde_json::{json, Value};

/// Element types a plugin can use. Values travel as JSON numbers (exact for 32-bit integers and
/// floats, and for 64-bit integers up to 2^53, which covers token ids).
pub const DTYPES: [&str; 5] = ["float32", "int64", "int32", "uint8", "bool"];

#[derive(Clone, Debug, PartialEq)]
pub struct Tensor {
    pub dtype: String,
    pub shape: Vec<usize>,
    pub data: Vec<f64>,
}

/// Most elements one tensor of a plugin may have (keeps a runaway plugin from asking for gigabytes).
pub const MAX_ELEMENTS: usize = 16 * 1024 * 1024;

impl Tensor {
    pub fn from_json(v: &Value) -> Result<Tensor, String> {
        let dtype = v.get("dtype").and_then(Value::as_str).unwrap_or("float32").to_string();
        if !DTYPES.contains(&dtype.as_str()) {
            return Err(format!("dtype {dtype:?} is not supported (use one of {})", DTYPES.join(", ")));
        }
        let shape: Vec<usize> = v
            .get("shape")
            .and_then(Value::as_array)
            .ok_or("a tensor needs a shape, e.g. [1, 5]")?
            .iter()
            .map(|d| d.as_u64().map(|d| d as usize).ok_or("shape must be non-negative integers"))
            .collect::<Result<_, _>>()?;
        let count = shape.iter().try_fold(1usize, |a, &d| a.checked_mul(d)).filter(|&n| n <= MAX_ELEMENTS).ok_or("the tensor is too large")?;
        let data: Vec<f64> = v
            .get("data")
            .and_then(Value::as_array)
            .ok_or("a tensor needs data (a flat list of numbers)")?
            .iter()
            .map(|x| match x {
                Value::Bool(b) => Ok(*b as u8 as f64),
                other => other.as_f64().ok_or("tensor data must be numbers"),
            })
            .collect::<Result<_, _>>()?;
        if data.len() != count {
            return Err(format!("shape {shape:?} needs {count} values, got {}", data.len()));
        }
        Ok(Tensor { dtype, shape, data })
    }

    pub fn to_json(&self) -> Value {
        json!({ "dtype": self.dtype, "shape": self.shape, "data": self.data })
    }
}

/// A loaded model's input and output names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: u32,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

/// The inference engine behind `oxelis.ml`.
pub trait Ml: Send + Sync {
    /// Loads the `.onnx` file at `path` (already checked to be inside the plugin folder).
    fn load(&self, path: &std::path::Path) -> Result<ModelInfo, String>;
    /// Runs model `id`; `wanted` names the outputs to return (empty: all).
    fn run(&self, id: u32, feeds: &[(String, Tensor)], wanted: &[String]) -> Result<Vec<(String, Tensor)>, String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tensors_are_checked_when_they_come_from_a_plugin() {
        let t = Tensor::from_json(&json!({ "dtype": "int64", "shape": [1, 3], "data": [1, 2, 3] })).unwrap();
        assert_eq!((t.dtype.as_str(), t.shape.clone(), t.data.clone()), ("int64", vec![1, 3], vec![1.0, 2.0, 3.0]));
        assert_eq!(Tensor::from_json(&json!({ "shape": [2], "data": [0.5, 1.5] })).unwrap().dtype, "float32", "float32 is the default");
        assert_eq!(Tensor::from_json(&json!({ "dtype": "bool", "shape": [2], "data": [true, false] })).unwrap().data, vec![1.0, 0.0]);
        for (bad, why) in [
            (json!({ "dtype": "complex", "shape": [1], "data": [1] }), "dtype"),
            (json!({ "shape": [2, 2], "data": [1, 2, 3] }), "needs 4"),
            (json!({ "shape": [-1], "data": [] }), "non-negative"),
            (json!({ "data": [1] }), "shape"),
            (json!({ "shape": [1] }), "data"),
            (json!({ "shape": [1], "data": ["x"] }), "numbers"),
            (json!({ "shape": [100000, 100000], "data": [] }), "too large"),
            (json!({ "shape": [usize::MAX, 2], "data": [] }), "too large"),
        ] {
            let e = Tensor::from_json(&bad).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
        }
        assert_eq!(t.to_json()["shape"], json!([1, 3]));
    }
}
