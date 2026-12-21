//! Minimal NSKeyedArchiver decoder on top of the `plist` crate.
//!
//! Objects are resolved lazily through [`Node`] handles, so reference cycles
//! (e.g. fixture -> universe -> fixtures) are harmless.

use std::path::Path;

use plist::{Dictionary, Value};

use crate::ImportError;

static NULL: Value = Value::Boolean(false);
const NULL_STR: &str = "$null";

pub struct Archive {
    objects: Vec<Value>,
    top: Dictionary,
}

impl Archive {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ImportError> {
        let value = Value::from_reader(std::io::Cursor::new(bytes))
            .map_err(|e| ImportError::Plist(e.to_string()))?;
        Self::from_value(value)
    }

    pub fn from_path(path: &Path) -> Result<Self, ImportError> {
        let bytes =
            std::fs::read(path).map_err(|e| ImportError::Io(format!("{}: {e}", path.display())))?;
        Self::from_bytes(&bytes)
    }

    pub fn from_value(value: Value) -> Result<Self, ImportError> {
        let mut root = value
            .into_dictionary()
            .ok_or_else(|| ImportError::NotArchive("root is not a dictionary".into()))?;
        let is_keyed = root
            .get("$archiver")
            .and_then(Value::as_string)
            .map(|s| s == "NSKeyedArchiver")
            .unwrap_or(false);
        if !is_keyed {
            return Err(ImportError::NotArchive(
                "missing $archiver = NSKeyedArchiver".into(),
            ));
        }
        let objects = root
            .remove("$objects")
            .and_then(Value::into_array)
            .ok_or_else(|| ImportError::NotArchive("missing $objects".into()))?;
        let top = root
            .remove("$top")
            .and_then(Value::into_dictionary)
            .ok_or_else(|| ImportError::NotArchive("missing $top".into()))?;
        Ok(Self { objects, top })
    }

    /// A node of the `$top` dictionary.
    pub fn top(&self, key: &str) -> Option<Node<'_>> {
        self.top.get(key).map(|v| Node::new(self, v))
    }

    fn deref<'a>(&'a self, mut v: &'a Value) -> &'a Value {
        // Bounded to defend against malicious UID chains.
        for _ in 0..16 {
            match v {
                Value::Uid(u) => match self.objects.get(u.get() as usize) {
                    Some(next) => v = next,
                    None => return &NULL,
                },
                _ => return v,
            }
        }
        &NULL
    }
}

#[derive(Clone, Copy)]
pub struct Node<'a> {
    ar: &'a Archive,
    v: &'a Value,
}

impl<'a> Node<'a> {
    fn new(ar: &'a Archive, v: &'a Value) -> Self {
        Node { ar, v: ar.deref(v) }
    }

    pub fn is_null(&self) -> bool {
        (matches!(self.v, Value::String(s) if s == NULL_STR)) || std::ptr::eq(self.v, &NULL)
    }

    fn dict(&self) -> Option<&'a Dictionary> {
        self.v.as_dictionary()
    }

    /// `$classname` of an archived object.
    pub fn class_name(&self) -> Option<&'a str> {
        let class = Node::new(self.ar, self.dict()?.get("$class")?);
        class.dict()?.get("$classname")?.as_string()
    }

    /// Look up a key: direct dictionary key (keyed-coder object) or via
    /// `NS.keys`/`NS.objects` (NSDictionary).
    pub fn get(&self, key: &str) -> Option<Node<'a>> {
        let d = self.dict()?;
        if let Some(v) = d.get(key) {
            return Some(Node::new(self.ar, v));
        }
        let keys = Node::new(self.ar, d.get("NS.keys")?).v.as_array()?;
        let vals = Node::new(self.ar, d.get("NS.objects")?).v.as_array()?;
        let idx = keys
            .iter()
            .position(|k| Node::new(self.ar, k).v.as_string() == Some(key))?;
        vals.get(idx).map(|v| Node::new(self.ar, v))
    }

    /// Like `get` but maps `$null` to `None`.
    pub fn get_nn(&self, key: &str) -> Option<Node<'a>> {
        self.get(key).filter(|n| !n.is_null())
    }

    pub fn str(&self) -> Option<&'a str> {
        self.v.as_string().filter(|s| *s != "$null")
    }

    pub fn i64(&self) -> Option<i64> {
        match self.v {
            Value::Integer(i) => i.as_signed().or_else(|| i.as_unsigned().map(|u| u as i64)),
            Value::Real(r) => Some(*r as i64),
            Value::Boolean(b) => Some(*b as i64),
            _ => None,
        }
    }

    pub fn f64(&self) -> Option<f64> {
        match self.v {
            Value::Real(r) => Some(*r),
            Value::Integer(i) => i
                .as_signed()
                .map(|x| x as f64)
                .or_else(|| i.as_unsigned().map(|u| u as f64)),
            _ => None,
        }
    }

    pub fn bool(&self) -> Option<bool> {
        match self.v {
            Value::Boolean(b) => Some(*b),
            Value::Integer(_) => self.i64().map(|i| i != 0),
            _ => None,
        }
    }

    pub fn bytes(&self) -> Option<&'a [u8]> {
        match self.v {
            Value::Data(d) => Some(d),
            // NSData / NSMutableData wrap the bytes in NS.data
            Value::Dictionary(d) => match Node::new(self.ar, d.get("NS.data")?).v {
                Value::Data(b) => Some(b),
                _ => None,
            },
            _ => None,
        }
    }

    /// Elements of an NSArray / NSSet (`NS.objects`) or of a bare plist array.
    pub fn items(&self) -> Vec<Node<'a>> {
        if let Some(a) = self.v.as_array() {
            return a.iter().map(|v| Node::new(self.ar, v)).collect();
        }
        self.dict()
            .and_then(|d| d.get("NS.objects"))
            .and_then(|v| Node::new(self.ar, v).v.as_array())
            .map(|a| a.iter().map(|v| Node::new(self.ar, v)).collect())
            .unwrap_or_default()
    }

    /// Key/value pairs of an NSDictionary.
    pub fn entries(&self) -> Vec<(String, Node<'a>)> {
        let Some(d) = self.dict() else { return vec![] };
        let keys = d
            .get("NS.keys")
            .and_then(|v| Node::new(self.ar, v).v.as_array());
        let vals = d
            .get("NS.objects")
            .and_then(|v| Node::new(self.ar, v).v.as_array());
        match (keys, vals) {
            (Some(k), Some(v)) => k
                .iter()
                .zip(v.iter())
                .filter_map(|(k, v)| {
                    Some((
                        Node::new(self.ar, k).v.as_string()?.to_string(),
                        Node::new(self.ar, v),
                    ))
                })
                .collect(),
            _ => vec![],
        }
    }

    /// NSUUID -> uuid::Uuid.
    pub fn uuid(&self) -> Option<uuid::Uuid> {
        let b = Node::new(self.ar, self.dict()?.get("NS.uuidbytes")?).v;
        match b {
            Value::Data(d) => uuid::Uuid::from_slice(d).ok(),
            _ => None,
        }
    }

    /// NSIndexSet / NSMutableIndexSet -> sorted indexes (best effort, capped).
    pub fn index_set(&self) -> Vec<u64> {
        const CAP: u64 = 1 << 16;
        let mut out = Vec::new();
        let count = self.get("NSRangeCount").and_then(|n| n.i64()).unwrap_or(0);
        let mut push = |loc: u64, len: u64| {
            for i in loc..loc.saturating_add(len.min(CAP)) {
                if out.len() as u64 >= CAP {
                    break;
                }
                out.push(i);
            }
        };
        if count == 1 {
            if let (Some(loc), Some(len)) = (
                self.get("NSLocation").and_then(|n| n.i64()),
                self.get("NSLength").and_then(|n| n.i64()),
            ) {
                push(loc.max(0) as u64, len.max(0) as u64);
            }
        } else if count > 1 {
            if let Some(data) = self.get("NSRangeData").and_then(|n| n.bytes()) {
                // Pairs of LEB128 varints: (absolute location, length).
                // Verified against library files, e.g. `00 05 0a 05 14 05`
                // = {0..5, 10..15, 20..25}.
                let mut pos = 0usize;
                let read = |pos: &mut usize| -> Option<u64> {
                    let mut v = 0u64;
                    let mut shift = 0;
                    loop {
                        let b = *data.get(*pos)?;
                        *pos += 1;
                        v |= ((b & 0x7f) as u64).checked_shl(shift)?;
                        if b & 0x80 == 0 {
                            return Some(v);
                        }
                        shift += 7;
                        if shift > 56 {
                            return None;
                        }
                    }
                };
                while let (Some(loc), Some(len)) = (read(&mut pos), read(&mut pos)) {
                    push(loc, len);
                }
                out.sort_unstable();
                out.dedup();
            }
        }
        out
    }
}
