//! The CBOR profile of CRUST-1, section 2.

use minicbor::data::{Int, Type};
use minicbor::{Decoder, Encoder};

const MAX_DEPTH: usize = 8;
const MAX_ITEMS: usize = 1024;

/// A decoded item. Maps keep the order of the encoding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Uint(u64),
    /// A negative integer, always below zero.
    Negative(i128),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<Value>),
    Map(Vec<(Value, Value)>),
    Bool(bool),
    Null,
}

impl Value {
    pub fn text(value: impl Into<String>) -> Self {
        Self::Text(value.into())
    }

    /// Builds a map with integer keys, which must be given in ascending order.
    pub(crate) fn fields<const N: usize>(fields: [(u64, Value); N]) -> Self {
        debug_assert!(fields.is_sorted_by(|a, b| a.0 < b.0));
        Self::Map(fields.map(|(key, value)| (Self::Uint(key), value)).into())
    }
}

/// The input does not follow the profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invalid;

impl From<minicbor::decode::Error> for Invalid {
    fn from(_: minicbor::decode::Error) -> Self {
        Self
    }
}

/// Decodes exactly one item and checks every rule of the profile.
pub fn decode(input: &[u8]) -> Result<Value, Invalid> {
    let mut reader = Reader {
        decoder: Decoder::new(input),
        items: 0,
    };
    let value = reader.item(1)?;
    // Encoding again catches overlong integers and lengths, and trailing data.
    if encode(&value) == input {
        Ok(value)
    } else {
        Err(Invalid)
    }
}

/// Encodes a value. The result follows the profile if the map keys of the
/// value are sorted and the limits are respected.
pub fn encode(value: &Value) -> Vec<u8> {
    let mut encoder = Encoder::new(Vec::new());
    write(&mut encoder, value).expect("writing to a Vec cannot fail");
    encoder.into_writer()
}

struct Reader<'a> {
    decoder: Decoder<'a>,
    items: usize,
}

impl Reader<'_> {
    fn item(&mut self, depth: usize) -> Result<Value, Invalid> {
        self.items += 1;
        if depth > MAX_DEPTH || self.items > MAX_ITEMS {
            return Err(Invalid);
        }
        let decoder = &mut self.decoder;
        Ok(match decoder.datatype()? {
            Type::U8 | Type::U16 | Type::U32 | Type::U64 => Value::Uint(decoder.u64()?),
            Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::Int => {
                Value::Negative(decoder.int()?.into())
            }
            Type::Bytes => Value::Bytes(decoder.bytes()?.to_vec()),
            Type::String => Value::Text(decoder.str()?.to_owned()),
            Type::Bool => Value::Bool(decoder.bool()?),
            Type::Null => {
                decoder.null()?;
                Value::Null
            }
            Type::Array => {
                let length = decoder.array()?;
                self.array(length, depth)?
            }
            Type::Map => {
                let length = decoder.map()?;
                self.map(length, depth)?
            }
            _ => return Err(Invalid),
        })
    }

    /// Turns a declared length into a safe one. Every entry needs at least
    /// `width` more items, so a length that cannot fit is refused at once.
    fn length(&self, declared: Option<u64>, width: usize) -> Result<usize, Invalid> {
        let length = usize::try_from(declared.ok_or(Invalid)?).map_err(|_| Invalid)?;
        let needed = length.checked_mul(width).ok_or(Invalid)?;
        let bytes_left = self.decoder.input().len() - self.decoder.position();
        if needed > MAX_ITEMS - self.items || needed > bytes_left {
            return Err(Invalid);
        }
        Ok(length)
    }

    fn array(&mut self, declared: Option<u64>, depth: usize) -> Result<Value, Invalid> {
        let length = self.length(declared, 1)?;
        let mut items = Vec::with_capacity(length);
        for _ in 0..length {
            items.push(self.item(depth + 1)?);
        }
        Ok(Value::Array(items))
    }

    fn map(&mut self, declared: Option<u64>, depth: usize) -> Result<Value, Invalid> {
        let length = self.length(declared, 2)?;
        let mut entries: Vec<(Value, Value)> = Vec::with_capacity(length);
        for _ in 0..length {
            let key = self.item(depth + 1)?;
            let in_order = match (&key, entries.last().map(|(previous, _)| previous)) {
                (Value::Uint(_) | Value::Text(_), None) => true,
                (Value::Uint(key), Some(Value::Uint(previous))) => previous < key,
                // The encoded form starts with the length.
                (Value::Text(key), Some(Value::Text(previous))) => {
                    (previous.len(), previous.as_bytes()) < (key.len(), key.as_bytes())
                }
                _ => false,
            };
            if !in_order {
                return Err(Invalid);
            }
            entries.push((key, self.item(depth + 1)?));
        }
        Ok(Value::Map(entries))
    }
}

type Written = Result<(), minicbor::encode::Error<std::convert::Infallible>>;

fn write(encoder: &mut Encoder<Vec<u8>>, value: &Value) -> Written {
    match value {
        Value::Uint(number) => encoder.u64(*number)?,
        Value::Negative(number) => {
            encoder.int(Int::try_from(*number).expect("negative integers come from CBOR"))?
        }
        Value::Bytes(bytes) => encoder.bytes(bytes)?,
        Value::Text(text) => encoder.str(text)?,
        Value::Bool(value) => encoder.bool(*value)?,
        Value::Null => encoder.null()?,
        Value::Array(items) => {
            encoder.array(items.len() as u64)?;
            return items.iter().try_for_each(|item| write(encoder, item));
        }
        Value::Map(entries) => {
            encoder.map(entries.len() as u64)?;
            return entries.iter().try_for_each(|(key, value)| {
                write(encoder, key)?;
                write(encoder, value)
            });
        }
    };
    Ok(())
}
