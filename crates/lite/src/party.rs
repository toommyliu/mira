use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Party {
    pub owner: String,
    pub members: Vec<String>,
}

#[derive(Deserialize)]
#[serde(tag = "cmd")]
pub enum PartyUpdate {
    #[serde(rename = "pa")]
    Joined { owner: String, ul: Vec<String> },
    #[serde(rename = "pr")]
    Removed { owner: String, unm: String },
    #[serde(rename = "pp")]
    Promoted { owner: String },
    #[serde(rename = "pc")]
    Disbanded,
}

impl Party {
    pub fn apply(&mut self, update: PartyUpdate, username: &str) {
        match update {
            PartyUpdate::Joined { owner, ul } => {
                if self.owner.is_empty() {
                    self.owner = owner;
                }
                for name in ul {
                    if name.eq_ignore_ascii_case(username) {
                        continue;
                    }
                    let lowered = name.to_lowercase();
                    if !self.members.contains(&lowered) {
                        self.members.push(lowered);
                    }
                }
            }
            PartyUpdate::Removed { unm, .. } if unm.eq_ignore_ascii_case(username) => {
                *self = Self::default();
            }
            PartyUpdate::Removed { owner, unm } => {
                self.owner = owner;
                self.members.retain(|name| !name.eq_ignore_ascii_case(&unm));
            }
            PartyUpdate::Promoted { owner } => self.owner = owner,
            PartyUpdate::Disbanded => *self = Self::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_party_joins_do_not_leave_ghost_members() {
        let mut party = Party::default();
        let join = || PartyUpdate::Joined {
            owner: "leader".into(),
            ul: vec!["me".into(), "Ally".into(), "ally".into(), "Mage".into()],
        };
        party.apply(join(), "me");
        party.apply(join(), "me");
        assert_eq!(party.members, ["ally", "mage"]);
        party.apply(
            PartyUpdate::Removed {
                owner: "leader".into(),
                unm: "ALLY".into(),
            },
            "me",
        );
        assert_eq!(party.members, ["mage"]);
    }
}
