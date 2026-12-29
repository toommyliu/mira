use super::{Value, packets::wire};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{name} sent {value:?} where {expected} was expected")]
pub(crate) struct DecodeError {
    name: &'static str,
    expected: &'static str,
    value: Value,
}

pub(super) trait Decode: Sized {
    const EXPECTED: &'static str;

    fn decode(value: Value) -> Result<Self, Value>;
}

impl Decode for () {
    const EXPECTED: &'static str = "nothing";

    fn decode(_: Value) -> Result<Self, Value> {
        Ok(())
    }
}

impl Decode for bool {
    const EXPECTED: &'static str = "a boolean";

    fn decode(value: Value) -> Result<Self, Value> {
        match value {
            Value::Bool(value) => Ok(value),
            value => Err(value),
        }
    }
}

impl Decode for f64 {
    const EXPECTED: &'static str = "a number";

    fn decode(value: Value) -> Result<Self, Value> {
        match value {
            Value::Number(value) => Ok(value),
            value => Err(value),
        }
    }
}

impl Decode for i32 {
    const EXPECTED: &'static str = "an int";

    fn decode(value: Value) -> Result<Self, Value> {
        match value {
            Value::Number(number) => wire::whole(number).ok_or(value),
            value => Err(value),
        }
    }
}

impl Decode for u32 {
    const EXPECTED: &'static str = "an unsigned int";

    fn decode(value: Value) -> Result<Self, Value> {
        match value {
            Value::Number(number) => wire::whole(number).ok_or(value),
            value => Err(value),
        }
    }
}

impl Decode for String {
    const EXPECTED: &'static str = "a string";

    fn decode(value: Value) -> Result<Self, Value> {
        match value {
            Value::String(value) => Ok(value),
            value => Err(value),
        }
    }
}

impl Decode for Option<String> {
    const EXPECTED: &'static str = "a string or null";

    fn decode(value: Value) -> Result<Self, Value> {
        match value {
            Value::String(value) => Ok(Some(value)),
            Value::Null | Value::Undefined => Ok(None),
            value => Err(value),
        }
    }
}

impl Decode for Value {
    const EXPECTED: &'static str = "a value";

    fn decode(value: Value) -> Result<Self, Value> {
        Ok(value)
    }
}

pub(super) fn decode<T: Decode>(name: &'static str, value: Value) -> Result<T, DecodeError> {
    T::decode(value).map_err(|value| DecodeError {
        name,
        expected: T::EXPECTED,
        value,
    })
}

pub(super) fn arg(args: &[Value], index: usize) -> Value {
    args.get(index).cloned().unwrap_or(Value::Undefined)
}

pub(super) struct Arguments {
    callback: &'static str,
    pub(super) values: std::vec::IntoIter<Value>,
}

impl Arguments {
    pub(super) fn new(callback: &'static str, values: Vec<Value>) -> Self {
        Self {
            callback,
            values: values.into_iter(),
        }
    }

    pub(super) fn take<T: Decode>(&mut self) -> Result<T, DecodeError> {
        let value = self.values.next().ok_or(DecodeError {
            name: self.callback,
            expected: T::EXPECTED,
            value: Value::Undefined,
        })?;
        decode(self.callback, value)
    }

    pub(super) fn nullable<T: Decode>(&mut self) -> Result<Option<T>, DecodeError> {
        match self.values.next() {
            None | Some(Value::Null | Value::Undefined) => Ok(None),
            Some(value) => decode(self.callback, value).map(Some),
        }
    }

    pub(super) fn or_else<T: Decode>(
        &mut self,
        fallback: impl FnOnce() -> T,
    ) -> Result<T, DecodeError> {
        match self.values.next() {
            None | Some(Value::Undefined) => Ok(fallback()),
            Some(value) => decode(self.callback, value),
        }
    }
}
