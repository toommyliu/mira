use mira_protocol::session::ActionError;

use super::{ProtocolBackend, Result, world::available};
use crate::bridge::SettingsBackend;

impl SettingsBackend for ProtocolBackend<'_> {
    fn refresh(&self, _: bool, walk_speed: i32, provoke: bool, _: bool) -> Result<()> {
        if walk_speed > 0 {
            self.set_walk_speed(walk_speed)?;
        }
        if provoke {
            self.provoke_cell()?;
        }
        Ok(())
    }

    fn set_walk_speed(&self, speed: i32) -> Result<()> {
        self.session.walk_speed.set(speed.max(1) as u32);
        Ok(())
    }

    fn provoke_cell(&self) -> Result<()> {
        let ids: Vec<_> = self.read(|w| {
            w.room
                .monsters
                .iter()
                .filter(|(_, m)| available(w, m) && !m.vitals.dead())
                .map(|(id, _)| *id)
                .collect()
        });
        if ids.is_empty() {
            return Ok(());
        }
        self.send(async move |h| {
            match h.aggro(&ids).await {
                // Provoke ticks more often than the session allows identical requests.
                Err(ActionError::Superseded) => Ok(()),
                result => result,
            }
        })
    }

    fn enemy_magnet(&self) -> Result<()> {
        Ok(())
    }

    fn reset_custom_guild(&self) -> Result<()> {
        Ok(())
    }

    fn reset_custom_name(&self) -> Result<()> {
        Ok(())
    }

    fn set_ads_visible(&self, _: bool) -> Result<()> {
        Ok(())
    }

    fn set_animations_enabled(&self, _: bool) -> Result<()> {
        Ok(())
    }

    fn set_aura_huds_active(&self, _: bool) -> Result<()> {
        Ok(())
    }

    fn set_collisions_enabled(&self, _: bool) -> Result<()> {
        Ok(())
    }

    fn set_custom_guild(&self, _: String) -> Result<()> {
        Ok(())
    }

    fn set_custom_name(&self, _: String) -> Result<()> {
        Ok(())
    }

    fn set_frame_rate(&self, _: i32) -> Result<()> {
        Ok(())
    }

    fn set_infinite_range(&self, _: bool) -> Result<()> {
        Ok(())
    }

    fn set_other_players_visible(&self, _: bool) -> Result<()> {
        Ok(())
    }

    fn set_presenting(&self, _: bool) -> Result<()> {
        Ok(())
    }

    fn set_redacted(&self, _: bool) -> Result<()> {
        Ok(())
    }

    fn set_skip_cutscenes(&self, _: bool) -> Result<()> {
        Ok(())
    }

    fn set_stage_frame_rate(&self, _: i32) -> Result<()> {
        Ok(())
    }

    fn set_world_visible(&self, _: bool) -> Result<()> {
        Ok(())
    }
}
