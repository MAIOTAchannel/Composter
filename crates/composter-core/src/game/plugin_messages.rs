//! Custom payloads from the client (`ServerboundCustomPayloadPacket`): the brand, the channel
//! registration of the plugin-message transport, and plugin messages themselves.

use super::Game;
use crate::extension::Event;

/// `ServerboundCustomPayloadPacket` data limit.
pub(super) const MAX_PAYLOAD: usize = 32_767;
/// Channels one client may register (Bukkit's `Messenger.MAX_CHANNELS_PER_PLAYER`).
const MAX_CHANNELS: usize = 128;
/// Longest channel name Bukkit accepts.
const MAX_CHANNEL_NAME: usize = 64;

impl Game {
    /// A client's answer to a cookie request: announced as the `cookie_response` occurrence
    /// (`strs` = player uuid, key, payload as hex; `nums` = [present]).
    pub(super) fn cookie_response(&mut self, i: usize, key: String, data: Option<Vec<u8>>) {
        if self.players[i].closing {
            return;
        }
        let hex = data
            .as_deref()
            .map(|d| d.iter().map(|b| format!("{b:02x}")).collect::<String>())
            .unwrap_or_default();
        let uuid = self.players[i].profile.uuid.to_string();
        let mut nums = vec![if data.is_some() { 1.0 } else { 0.0 }];
        self.occur("cookie_response", vec![uuid, key, hex], &mut nums);
    }

    /// `Player.storeCookie` / `Player.retrieveCookie`.
    pub(super) fn cookie_request(&mut self, i: usize, key: &str, store: Option<Vec<u8>>) -> bool {
        if self.players[i].closing {
            return false;
        }
        let key = key.to_owned();
        let update = match store {
            Some(data) => crate::session::ViewUpdate::StoreCookie { key, data },
            None => crate::session::ViewUpdate::RequestCookie { key },
        };
        self.players[i].send(update);
        true
    }
    /// `PlayerRegisterChannelEvent` / `PlayerUnregisterChannelEvent`: the client (un)registered `channel`.
    fn channel_changed(&mut self, i: usize, kind: &'static str, channel: String) {
        if self.listening() {
            let uuid = self.players[i].profile.uuid.to_string();
            self.occur(kind, vec![uuid, channel], &mut Vec::new());
        }
    }
    pub(super) fn plugin_message(&mut self, i: usize, channel: String, data: Vec<u8>) {
        if self.players[i].closing || data.len() > MAX_PAYLOAD {
            return;
        }
        match channel.as_str() {
            "minecraft:brand" => {
                // A string: VarInt length, then UTF-8 (vanilla limits it to 32767 chars).
                if let Some(brand) = read_string(&data) {
                    self.players[i].client_brand = Some(brand);
                }
            }
            "minecraft:register" => {
                for name in split_channels(&data) {
                    if self.players[i].plugin_channels.len() < MAX_CHANNELS
                        && self.players[i].plugin_channels.insert(name.clone())
                    {
                        self.channel_changed(i, "register_channel", name);
                    }
                }
            }
            "minecraft:unregister" => {
                for name in split_channels(&data) {
                    if self.players[i].plugin_channels.remove(&name) {
                        self.channel_changed(i, "unregister_channel", name);
                    }
                }
            }
            _ => {
                let mut event = Event::PluginMessage {
                    player: self.players[i].profile.uuid,
                    channel,
                    data,
                };
                self.fire(&mut event);
            }
        }
    }
}

fn read_string(data: &[u8]) -> Option<String> {
    let mut len = 0usize;
    let mut shift = 0;
    let mut at = 0;
    loop {
        let byte = *data.get(at)?;
        at += 1;
        len |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 14 {
            return None;
        }
    }
    let bytes = data.get(at..at.checked_add(len)?)?;
    String::from_utf8(bytes.to_vec()).ok()
}

/// The NUL-separated channel names of a register/unregister payload.
fn split_channels(data: &[u8]) -> Vec<String> {
    data.split(|b| *b == 0)
        .filter(|name| !name.is_empty() && name.len() <= MAX_CHANNEL_NAME)
        .filter_map(|name| String::from_utf8(name.to_vec()).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_and_channels_parse() {
        assert_eq!(
            read_string(&[7, b'v', b'a', b'n', b'i', b'l', b'l', b'a']).as_deref(),
            Some("vanilla")
        );
        assert_eq!(read_string(&[5, b'a']), None);
        assert_eq!(
            split_channels(b"a:b\0c:d\0\0"),
            vec!["a:b".to_string(), "c:d".to_string()]
        );
    }
}
