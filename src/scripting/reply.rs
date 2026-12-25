use serde::{Serialize, Serializer};

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Answer<T, R> {
    Success {
        ok: Flag<true>,
        #[serde(flatten)]
        data: T,
    },
    Failure {
        ok: Flag<false>,
        reason: R,
        message: String,
    },
}

impl<T, R> Answer<T, R> {
    pub(super) fn success(data: T) -> Self {
        Self::Success { ok: Flag, data }
    }

    pub(super) fn failure(reason: R, message: String) -> Self {
        Self::Failure {
            ok: Flag,
            reason,
            message,
        }
    }
}

pub(super) struct Flag<const OK: bool>;

impl<const OK: bool> Serialize for Flag<OK> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(OK)
    }
}
