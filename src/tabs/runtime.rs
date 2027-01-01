use crate::{
    accounts::account_settings::ClientMode,
    domain::auth::{Credentials, Request as AuthRequest},
    lite, ruffle,
    scripting::ToPlayer,
    session::{Command, PlayerExit},
};
use tokio::sync::watch;

pub(crate) enum Runtime {
    Standard(ruffle::Runtime),
    Lite(lite::Runtime),
}

impl From<ruffle::Runtime> for Runtime {
    fn from(runtime: ruffle::Runtime) -> Self {
        Self::Standard(runtime)
    }
}

impl Runtime {
    pub(crate) fn mode(&self) -> ClientMode {
        match self {
            Self::Standard(_) => ClientMode::Standard,
            Self::Lite(_) => ClientMode::Lite,
        }
    }

    pub(crate) fn standard(&self) -> Option<&ruffle::Runtime> {
        match self {
            Self::Standard(runtime) => Some(runtime),
            Self::Lite(_) => None,
        }
    }

    pub(crate) fn standard_mut(&mut self) -> Option<&mut ruffle::Runtime> {
        match self {
            Self::Standard(runtime) => Some(runtime),
            Self::Lite(_) => None,
        }
    }

    pub(crate) fn exit(&self) -> &PlayerExit {
        match self {
            Self::Standard(runtime) => &runtime.exit,
            Self::Lite(runtime) => &runtime.exit,
        }
    }

    pub(crate) fn stop(&mut self) {
        match self {
            Self::Standard(runtime) => runtime.stop(),
            Self::Lite(runtime) => runtime.stop(),
        }
    }

    pub(crate) fn closing(&self) -> bool {
        match self {
            Self::Standard(runtime) => runtime.closing(),
            Self::Lite(runtime) => runtime.closing(),
        }
    }

    pub(crate) fn until_stop(&self) -> Option<watch::Receiver<()>> {
        match self {
            Self::Standard(runtime) => runtime.until_stop(),
            Self::Lite(runtime) => runtime.until_stop(),
        }
    }

    pub(crate) fn script_sender(&self) -> Box<dyn Fn(ToPlayer) + Send> {
        match self {
            Self::Standard(runtime) => runtime.script_sender(),
            Self::Lite(runtime) => runtime.script_sender(),
        }
    }

    pub(crate) fn command(&self, command: Command) {
        match self {
            Self::Standard(runtime) => runtime.command(command),
            Self::Lite(runtime) => runtime.command(command),
        }
    }

    pub(crate) fn sign_in(&self, credentials: Credentials, server: Option<String>) {
        self.login(AuthRequest::SignIn {
            credentials,
            server,
        });
    }

    pub(crate) fn relog(&self) {
        self.login(AuthRequest::Relog);
    }

    fn login(&self, request: AuthRequest) {
        match self {
            Self::Standard(runtime) => runtime.login(request),
            Self::Lite(runtime) => runtime.login(request),
        }
    }
}
