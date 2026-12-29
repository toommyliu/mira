use super::*;

pub(super) struct Mock(pub(super) Cell<Option<&'static str>>);

pub(super) trait Sample: Sized {
    fn sample() -> (Self, Value);
}

macro_rules! samples {
    ($($ty:ty => ($typed:expr, $encoded:expr)),* $(,)?) => {$(
        impl Sample for $ty {
            fn sample() -> (Self, Value) {
                ($typed, $encoded)
            }
        }
    )*};
}

samples! {
    () => ((), Value::Undefined),
    bool => (true, Value::Bool(true)),
    u32 => (42, Value::Number(42.0)),
    Vec<Value> => (vec![], Value::Undefined),
    i32 => (17, Value::Number(17.0)),
    f64 => (1.5, Value::Number(1.5)),
    String => ("Hero".into(), "Hero".into()),
    Option<String> => (Some("Enter".into()), "Enter".into()),
    Value => (Value::List(vec![]), Value::List(vec![])),
    Option<Value> => (None, Value::Null),
    GameAction => (GameAction::Rest, "rest".into()),
}

macro_rules! mock {
    ($($namespace:ident { $($name:literal => $method:ident($($arg:ty),*) -> $reply:ty;)* })*) => {
        use super::backend_tests::{Mock, Sample};

        $(impl $namespace for Mock {
            $(fn $method(&self, $(_: $arg),*) -> Result<$reply, BridgeError> {
                self.0.set(Some($name));
                Ok(<$reply as Sample>::sample().0)
            })*
        })*

        impl Mock {
            pub(super) fn example(callback: &str) -> (Vec<Value>, Value) {
                match callback {
                    $($($name => (vec![$(<$arg as Sample>::sample().1),*], <$reply as Sample>::sample().1),)*)*
                    _ => panic!("missing backend method for {callback}"),
                }
            }
        }
    };
}
pub(super) use mock;

#[test]
fn every_export_dispatches_to_its_namespace_or_reports_unsupported() {
    for &name in EXPORTS {
        let backend = Mock(Cell::default());
        if name.starts_with("flash.") || name.starts_with("extras.") || name.starts_with("skua.") {
            assert_eq!(
                dispatch(&backend, name, vec![]),
                Err(BridgeError::Unsupported(name))
            );
            assert_eq!(backend.0.get(), None);
        } else {
            let (args, reply) = Mock::example(name);
            assert_eq!(dispatch(&backend, name, args), Ok(reply), "{name}");
            assert_eq!(backend.0.get(), Some(name));
        }
    }
}

#[test]
fn malformed_arguments_and_unknown_methods_never_reach_the_backend() {
    let backend = Mock(Cell::default());
    for (name, args) in [
        ("auth.login", vec!["Hero".into()]),
        ("world.isActionAvailable", vec!["unknown".into()]),
        ("player.jump", vec!["Enter".into(), Value::Bool(true)]),
        ("inventory.getItem", vec![]),
    ] {
        assert!(
            matches!(dispatch(&backend, name, args), Err(BridgeError::Decode(_))),
            "{name}"
        );
    }
    assert_eq!(
        dispatch(&backend, "world.unknown", vec![]),
        Err(BridgeError::Unavailable("world.unknown"))
    );
    assert_eq!(backend.0.get(), None);
}
