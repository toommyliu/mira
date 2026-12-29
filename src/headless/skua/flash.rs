use super::*;
use crate::bridge::FlashBackend;

impl FlashBackend for ProtocolBackend<'_> {
    fn call_game_function(&self, _: String, _: Vec<Value>) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn call_game_function0(&self, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_array_object(&self, _: String, _: i32) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_game_object(&self, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_game_object_key(&self, _: String, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_game_object_s(&self, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn is_null(&self, _: String) -> Result<bool> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn select_array_objects(&self, _: String, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn set_array_object(&self, _: String, _: i32, _: Value) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn set_game_object(&self, _: String, _: Value) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn set_game_object_key(&self, _: String, _: String, _: Value) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }
}
