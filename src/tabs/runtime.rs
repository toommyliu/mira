use crate::{
    accounts::account_settings::ClientMode,
    domain::auth::Credentials,
    headless, ruffle,
    scripting::ToPlayer,
    session::{Command, PlayerExit},
};
use tokio::sync::watch;

pub(crate) enum Runtime {
    Headed(ruffle::Runtime),
    Headless(headless::Runtime),
}

impl From<ruffle::Runtime> for Runtime {
    fn from(runtime: ruffle::Runtime) -> Self {
        Self::Headed(runtime)
    }
}

impl Runtime {
    pub(crate) fn mode(&self) -> ClientMode {
        match self {
            Self::Headed(_) => ClientMode::Headed,
            Self::Headless(_) => ClientMode::Headless,
        }
    }

    pub(crate) fn headed(&self) -> Option<&ruffle::Runtime> {
        match self {
            Self::Headed(runtime) => Some(runtime),
            Self::Headless(_) => None,
        }
    }

    pub(crate) fn headed_mut(&mut self) -> Option<&mut ruffle::Runtime> {
        match self {
            Self::Headed(runtime) => Some(runtime),
            Self::Headless(_) => None,
        }
    }

    pub(crate) fn exit(&self) -> &PlayerExit {
        match self {
            Self::Headed(runtime) => &runtime.exit,
            Self::Headless(runtime) => &runtime.exit,
        }
    }

    pub(crate) fn stop(&mut self) {
        match self {
            Self::Headed(runtime) => runtime.stop(),
            Self::Headless(runtime) => runtime.stop(),
        }
    }

    pub(crate) fn closing(&self) -> bool {
        match self {
            Self::Headed(runtime) => runtime.closing(),
            Self::Headless(runtime) => runtime.closing(),
        }
    }

    pub(crate) fn until_stop(&self) -> Option<watch::Receiver<()>> {
        match self {
            Self::Headed(runtime) => runtime.until_stop(),
            Self::Headless(runtime) => runtime.until_stop(),
        }
    }

    pub(crate) fn script_sender(&self) -> Box<dyn Fn(ToPlayer) + Send> {
        match self {
            Self::Headed(runtime) => runtime.script_sender(),
            Self::Headless(runtime) => runtime.script_sender(),
        }
    }

    pub(crate) fn command(&self, command: Command) {
        match self {
            Self::Headed(runtime) => runtime.command(command),
            Self::Headless(runtime) => runtime.command(command),
        }
    }

    pub(crate) fn sign_in(&self, credentials: Credentials, server: Option<String>) {
        match self {
            Self::Headed(runtime) => runtime.sign_in(credentials, server),
            Self::Headless(runtime) => runtime.sign_in(credentials, server),
        }
    }

    pub(crate) fn relog(&self) {
        match self {
            Self::Headed(runtime) => runtime.relog(),
            Self::Headless(runtime) => runtime.relog(),
        }
    }
}
