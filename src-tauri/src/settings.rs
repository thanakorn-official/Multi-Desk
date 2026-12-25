use multi_desk_share::layout::Layout;
use multi_desk_share::secret::{hex, unhex};
use multi_desk_share::wire::{Id, Message};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Th,
    En,
}

/// What the window may know and change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Closing the window leaves the PCs connected.
    pub keep_running: bool,
    pub auto_update: bool,
    pub language: Language,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            keep_running: true,
            auto_update: true,
            language: Language::default(),
        }
    }
}

/// What connects this PC to the others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Pcs {
    pub on: bool,
    /// Whether text that is copied on one PC can be pasted on the others.
    pub shares_text: bool,
    pub(crate) id: String,
    /// Sealed by Windows, so that nobody else can read it.
    pub key: Option<String>,
    /// Those that are not found by themselves.
    pub addresses: Vec<String>,
    pub(crate) layout: String,
}

impl Default for Pcs {
    fn default() -> Self {
        Self {
            on: false,
            shares_text: true,
            id: String::new(),
            key: None,
            addresses: Vec::new(),
            layout: String::new(),
        }
    }
}

impl Pcs {
    /// Which PC this is, once it was given an id.
    pub fn id(&self) -> Option<Id> {
        unhex(&self.id).and_then(|id| Some(Id(id.try_into().ok()?)))
    }

    pub fn set_id(&mut self, id: Option<Id>) {
        self.id = id.map(|id| hex(&id.0)).unwrap_or_default();
    }

    pub fn layout(&self) -> Layout {
        match unhex(&self.layout).and_then(|bytes| Message::decode(&bytes)) {
            Some(Message::Layout { rev, by, cells }) => Layout { rev, by, cells },
            _ => Layout::default(),
        }
    }

    pub fn set_layout(&mut self, layout: &Layout) {
        self.layout = hex(&layout.message().encode());
    }

    /// From the settings of Cast 0.6.0, which this was a part of. `None` if it was never set up there.
    pub fn from_cast(text: &str) -> Option<Self> {
        let mut pcs = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once(' ')) {
            match name {
                "pcs" => pcs.on = value == "on",
                "pcs-text" => pcs.shares_text = value != "off",
                "pcs-id" => pcs.id = value.into(),
                "pcs-key" => pcs.key = Some(value.into()),
                "pcs-address" => pcs.addresses.push(value.into()),
                "pcs-layout" => pcs.layout = value.into(),
                _ => {}
            }
        }
        pcs.key.is_some().then_some(pcs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_the_pcs_stand_survives_being_stored() {
        let id = Id([0xab; 16]);
        let mut layout = Layout::default();
        layout.include(id, &[(id, "โต๊ะทำงาน".into())]);
        let mut pcs = Pcs::default();
        assert_eq!((pcs.id(), pcs.layout()), (None, Layout::default()));
        pcs.set_id(Some(id));
        pcs.set_layout(&layout);
        let again: Pcs = serde_json::from_str(&serde_json::to_string(&pcs).unwrap()).unwrap();
        assert_eq!((again.id(), again.layout()), (Some(id), layout));
        pcs.set_id(None);
        assert_eq!(pcs.id(), None);
    }

    #[test]
    fn what_was_set_up_in_cast_goes_on_here() {
        assert_eq!(Pcs::from_cast("ABC mirror\nwithout-monitor off\n"), None);
        assert_eq!(Pcs::from_cast("pcs on\n"), None);
        let id = "ab".repeat(16);
        let cast = format!(
            "pcs on\r\npcs-text off\npcs-id {id}\npcs-key 00ff\npcs-address 10.0.0.2\nABC extend\npcs-address laptop"
        );
        let pcs = Pcs::from_cast(&cast).unwrap();
        assert!(pcs.on && !pcs.shares_text);
        assert_eq!(pcs.id(), Some(Id([0xab; 16])));
        assert_eq!(pcs.key.as_deref(), Some("00ff"));
        assert_eq!(pcs.addresses, ["10.0.0.2", "laptop"]);
        // Nonsense counts as nothing.
        let odd = Pcs::from_cast("pcs-key 00\npcs-id xy\npcs-layout zz").unwrap();
        assert_eq!((odd.id(), odd.layout()), (None, Layout::default()));
    }
}
