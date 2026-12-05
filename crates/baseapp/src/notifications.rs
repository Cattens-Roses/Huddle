//! Local desktop notification preferences; room unread state is independent.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    #[default]
    System,
    Custom,
}
impl Provider {
    pub const ALL: [Self; 2] = [Self::System, Self::Custom];
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System (default)",
            Self::Custom => "Huddle (Zed style)",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Custom => "custom",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sound {
    #[default]
    Chime,
    Bell,
    Bubble,
    Ping,
    Warm,
}
impl Sound {
    pub const ALL: [Self; 5] = [
        Self::Chime,
        Self::Bell,
        Self::Bubble,
        Self::Ping,
        Self::Warm,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Chime => "Soft message",
            Self::Bell => "Low message",
            Self::Bubble => "Soft pop",
            Self::Ping => "Quiet tap",
            Self::Warm => "Double pop",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Chime => "chime",
            Self::Bell => "bell",
            Self::Bubble => "bubble",
            Self::Ping => "ping",
            Self::Warm => "warm",
        }
    }
    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationPreferences {
    pub provider: Provider,
    pub popup_sound: bool,
    pub sound: Sound,
    pub sound_volume: u8,
    pub sound_interval: u8,
    pub enabled: bool,
    pub direct_messages: bool,
    pub room_messages: bool,
    pub mentions: bool,
    pub thread_replies: bool,
    pub calls: bool,
    pub show_preview: bool,
    pub attention: bool,
}

impl Default for NotificationPreferences {
    fn default() -> Self {
        Self {
            provider: Provider::System,
            popup_sound: true,
            sound: Sound::Chime,
            sound_volume: 40,
            sound_interval: 1,
            enabled: true,
            direct_messages: true,
            room_messages: true,
            mentions: true,
            thread_replies: true,
            calls: true,
            show_preview: true,
            attention: true,
        }
    }
}

impl NotificationPreferences {
    pub fn normalized(mut self) -> Self {
        self.sound_volume = self.sound_volume.min(100);
        self.sound_interval = self.sound_interval.min(10);
        self
    }
    pub fn allows_message(self, direct: bool, thread: bool, mentioned: bool) -> bool {
        let category = if thread {
            self.thread_replies
        } else if direct {
            self.direct_messages
        } else {
            self.room_messages
        };
        self.enabled && (category || (mentioned && self.mentions))
    }

    pub fn allows_call(self) -> bool {
        self.enabled && self.calls
    }

    pub fn preview(self, body: String) -> String {
        if self.show_preview {
            body
        } else {
            "New message".into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_switch_blocks_all_alert_categories() {
        let prefs = NotificationPreferences {
            enabled: false,
            ..Default::default()
        };
        for direct in [false, true] {
            for thread in [false, true] {
                for mentioned in [false, true] {
                    assert!(!prefs.allows_message(direct, thread, mentioned));
                }
            }
        }
        assert!(!prefs.allows_call());
    }

    #[test]
    fn categories_and_mentions_are_independent() {
        let mut prefs = NotificationPreferences {
            direct_messages: false,
            room_messages: false,
            thread_replies: false,
            calls: false,
            ..Default::default()
        };
        assert!(!prefs.allows_message(true, false, false));
        assert!(!prefs.allows_message(false, false, false));
        assert!(!prefs.allows_message(false, true, false));
        assert!(prefs.allows_message(false, false, true));
        assert!(prefs.allows_message(true, true, true));
        assert!(!prefs.allows_call());
        prefs.mentions = false;
        assert!(!prefs.allows_message(false, false, true));
        prefs.direct_messages = true;
        assert!(prefs.allows_message(true, false, false));
        assert!(!prefs.allows_message(false, false, false));
        assert!(!prefs.allows_message(true, true, false));
        prefs.thread_replies = true;
        assert!(prefs.allows_message(false, true, false));
        prefs.room_messages = true;
        assert!(prefs.allows_message(false, false, true));
    }

    #[test]
    fn missing_fields_keep_defaults() {
        let prefs: NotificationPreferences = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
        assert!(!prefs.enabled);
        assert!(prefs.calls && prefs.show_preview && prefs.direct_messages);
        assert_eq!(prefs.provider, Provider::System);
        assert!(prefs.popup_sound);
        assert_eq!(prefs.sound, Sound::Chime);
        assert_eq!(prefs.sound_volume, 40);
        assert_eq!(prefs.sound_interval, 1);
    }

    #[test]
    fn notification_provider_round_trips_with_privacy_and_category_preferences() {
        let prefs = NotificationPreferences {
            provider: Provider::Custom,
            sound: Sound::Warm,
            sound_volume: 73,
            sound_interval: 4,
            show_preview: false,
            room_messages: false,
            ..Default::default()
        };
        let restored: NotificationPreferences =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(restored, prefs);
        assert_eq!(restored.preview("Hidden text".into()), "New message");
        assert!(!restored.allows_message(false, false, false));
    }

    #[test]
    fn notification_sound_ranges_are_clamped_without_enabling_alerts() {
        let prefs = NotificationPreferences {
            enabled: false,
            sound_volume: 255,
            sound_interval: 255,
            ..Default::default()
        }
        .normalized();
        assert!(!prefs.enabled);
        assert_eq!(prefs.sound_volume, 100);
        assert_eq!(prefs.sound_interval, 10);
        for sound in Sound::ALL {
            assert_eq!(
                serde_json::from_str::<Sound>(&serde_json::to_string(&sound).unwrap()).unwrap(),
                sound
            );
        }
    }

    #[test]
    fn notifications_can_hide_message_content() {
        let prefs = NotificationPreferences {
            show_preview: false,
            ..Default::default()
        };
        assert_eq!(prefs.preview("Private message text".into()), "New message");
        assert_eq!(
            NotificationPreferences::default().preview("A message".into()),
            "A message"
        );
    }
}
