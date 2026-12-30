//! Minimal reader for GGUF v2/v3: just the metadata and tensors a Llama model needs.
//! Every length is checked against the file size, so a damaged file is an error, not a crash.

use std::collections::HashMap;

#[derive(Debug)]
pub enum Value {
    Uint(u64),
    Float(f64),
    Str(String),
    Strings(Vec<String>),
    /// A type no setting here uses. Its contents are skipped.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dtype {
    F32,
    Q8_0,
    Unsupported(u32),
}

#[derive(Debug, Clone)]
pub struct TensorInfo {
    pub dims: Vec<usize>,
    pub dtype: Dtype,
    /// Byte offset from the start of the file.
    pub offset: usize,
    pub bytes: usize,
}

pub struct Gguf {
    pub meta: HashMap<String, Value>,
    pub tensors: HashMap<String, TensorInfo>,
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

type Res<T> = Result<T, String>;

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Res<&[u8]> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.data.len());
        let end = end.ok_or("unexpected end of file")?;
        let out = &self.data[self.at..end];
        self.at = end;
        Ok(out)
    }
    fn u32(&mut self) -> Res<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Res<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn size(&mut self) -> Res<usize> {
        usize::try_from(self.u64()?).map_err(|_| "size overflow".into())
    }
    fn string(&mut self) -> Res<String> {
        let n = self.size()?;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| "invalid UTF-8".into())
    }
    fn skip(&mut self, n: usize) -> Res<Value> {
        self.take(n).map(|_| Value::Other)
    }
    fn value(&mut self, kind: u32) -> Res<Value> {
        Ok(match kind {
            0 => Value::Uint(self.take(1)?[0].into()),
            1 | 7 => self.skip(1)?,
            2 => Value::Uint(u16::from_le_bytes(self.take(2)?.try_into().unwrap()).into()),
            3 => self.skip(2)?,
            4 => Value::Uint(self.u32()?.into()),
            5 => self.skip(4)?,
            6 => Value::Float(f32::from_bits(self.u32()?).into()),
            8 => Value::Str(self.string()?),
            9 => {
                let item = self.u32()?;
                let count = self.size()?;
                if item == 8 {
                    if count > (self.data.len() - self.at) / 8 {
                        return Err("string array exceeds the file".into());
                    }
                    let mut all = Vec::with_capacity(count.min(8192));
                    for _ in 0..count {
                        all.push(self.string()?);
                    }
                    Value::Strings(all)
                } else {
                    // This model family needs only flat arrays. Never recurse on
                    // nested metadata in a file loaded into the desktop process.
                    let width = match item {
                        0 | 1 | 7 => 1,
                        2 | 3 => 2,
                        4..=6 => 4,
                        10..=12 => 8,
                        _ => return Err(format!("unsupported array element type {item}")),
                    };
                    self.skip(count.checked_mul(width).ok_or("array too large")?)?
                }
            }
            10 => Value::Uint(self.u64()?),
            11 => self.skip(8)?,
            12 => Value::Float(f64::from_bits(self.u64()?)),
            _ => return Err(format!("unknown metadata type {kind}")),
        })
    }
}

impl Gguf {
    pub fn parse(data: &[u8]) -> Res<Self> {
        let mut r = Reader { data, at: 0 };
        if r.take(4)? != b"GGUF" {
            return Err("not a GGUF file".into());
        }
        let version = r.u32()?;
        if !(2..=3).contains(&version) {
            return Err(format!("unsupported GGUF version {version}"));
        }
        let tensor_count = r.size()?;
        let meta_count = r.size()?;
        let mut meta = HashMap::new();
        for _ in 0..meta_count {
            let key = r.string()?;
            let kind = r.u32()?;
            let value = r.value(kind)?;
            if meta.insert(key, value).is_some() {
                return Err("duplicate metadata key".into());
            }
        }
        let mut tensors = HashMap::new();
        for _ in 0..tensor_count {
            let name = r.string()?;
            let rank = r.u32()?;
            if !(1..=4).contains(&rank) {
                return Err(format!("{name}: bad rank {rank}"));
            }
            let mut dims = Vec::new();
            for _ in 0..rank {
                dims.push(r.size()?);
            }
            let kind = r.u32()?;
            let offset = r.size()?;
            let count = dims.iter().try_fold(1usize, |a, &b| a.checked_mul(b));
            let count = count.ok_or("tensor too large")?;
            let (dtype, bytes) = match kind {
                0 => (Dtype::F32, count.checked_mul(4)),
                8 if dims[0] % 32 == 0 => (Dtype::Q8_0, (count / 32).checked_mul(34)),
                k => (Dtype::Unsupported(k), Some(0)),
            };
            let bytes = bytes.ok_or("tensor too large")?;
            if tensors.insert(name, TensorInfo { dims, dtype, offset, bytes }).is_some() {
                return Err("duplicate tensor name".into());
            }
        }
        let align = match meta.get("general.alignment") {
            Some(Value::Uint(a)) if a.is_power_of_two() && *a <= 4096 => *a as usize,
            None => 32,
            _ => return Err("bad alignment".into()),
        };
        let base = r.at.next_multiple_of(align);
        for (name, t) in &mut tensors {
            t.offset = t.offset.checked_add(base).ok_or("tensor offset overflow")?;
            if t.offset.checked_add(t.bytes).is_none_or(|end| end > data.len()) {
                return Err(format!("{name}: tensor data is outside the file"));
            }
        }
        Ok(Self { meta, tensors })
    }

    pub fn uint(&self, key: &str) -> Res<usize> {
        match self.meta.get(key) {
            Some(Value::Uint(v)) => usize::try_from(*v).map_err(|_| format!("{key} too large")),
            _ => Err(format!("missing or invalid {key}")),
        }
    }
    pub fn float(&self, key: &str) -> Res<f32> {
        match self.meta.get(key) {
            Some(Value::Float(v)) if (*v as f32).is_finite() && (*v as f32) > 0.0 => Ok(*v as f32),
            _ => Err(format!("missing or invalid {key}")),
        }
    }
    pub fn text(&self, key: &str) -> Res<&str> {
        match self.meta.get(key) {
            Some(Value::Str(v)) => Ok(v),
            _ => Err(format!("missing or invalid {key}")),
        }
    }
    pub fn strings(&self, key: &str) -> Res<&[String]> {
        match self.meta.get(key) {
            Some(Value::Strings(v)) => Ok(v),
            _ => Err(format!("missing or invalid {key}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrays_are_flat_bounded_and_checked_before_allocation() {
        for (item, count) in [(9u32, 1u64), (8, u64::MAX), (12, u64::MAX), (4, 2)] {
            let mut bytes = item.to_le_bytes().to_vec();
            bytes.extend(count.to_le_bytes());
            bytes.extend([0; 4]);
            assert!(Reader { data: &bytes, at: 0 }.value(9).is_err());
        }
    }

    #[test]
    fn rejects_truncated_metadata_and_ambiguous_keys() {
        let mut bytes = b"GGUF".to_vec();
        bytes.extend(3u32.to_le_bytes());
        bytes.extend(0u64.to_le_bytes());
        bytes.extend(2u64.to_le_bytes());
        for _ in 0..2 {
            bytes.extend(1u64.to_le_bytes());
            bytes.push(b'k');
            bytes.extend(4u32.to_le_bytes());
            bytes.extend(0u32.to_le_bytes());
        }
        for n in 0..=bytes.len() {
            assert!(Gguf::parse(&bytes[..n]).is_err());
        }
    }
}
