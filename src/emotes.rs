//! Emotes of the Twitch chat: Twitch's own plus 7TV, BetterTTV and FrankerFaceZ.
use crate::net::api_agent;
use gpui::RenderImage;
use image::{AnimationDecoder, Frame, ImageFormat, codecs::gif::GifDecoder, codecs::webp::WebPDecoder};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::sync::Arc;

/// Word typed in the chat -> address of its picture.
pub(crate) type Names = HashMap<String, String>;

const MAX_FILE: usize = 2_000_000;
/// Decoded bytes; longer animations stay on their first frame, so one emote cannot fill the memory.
const MAX_ANIMATION: usize = 2_000_000;

/// Emote IDs end up in addresses.
pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(crate) fn twitch(id: &str) -> Option<String> {
    valid_id(id).then(|| format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/default/dark/2.0"))
}

fn add(names: &mut Names, emotes: &Value, word: &str, address: impl Fn(&str, &Value) -> String) {
    for emote in emotes.as_array().into_iter().flatten() {
        let id = match &emote["id"] {
            Value::String(id) => id.clone(),
            id => id.to_string(), // FrankerFaceZ uses numbers
        };
        if let Some(word) = emote[word].as_str().filter(|_| valid_id(&id)) {
            names.insert(word.into(), address(&id, emote));
        }
    }
}

// shortcut: 7TV overlay emotes ("zero-width") stand beside the previous one instead of on it; flags bit 0 marks them
fn add_7tv(names: &mut Names, set: &Value) {
    add(names, &set["emotes"], "name", |id, _| format!("https://cdn.7tv.app/emote/{id}/2x.webp"));
}

fn add_bttv(names: &mut Names, emotes: &Value) {
    add(names, emotes, "code", |id, _| format!("https://cdn.betterttv.net/emote/{id}/2x.webp"));
}

fn add_ffz(names: &mut Names, set: &Value) {
    add(names, &set["emoticons"], "name", |id, emote| {
        let size = if emote["urls"]["2"].is_string() { 2 } else { 1 };
        format!("https://cdn.frankerfacez.com/emote/{id}/{size}")
    });
}

/// Emotes everybody can use and those of one channel; a service that does not answer is left out.
pub(crate) fn load(channel: &str) -> Names {
    let get = |url: String| -> Value {
        api_agent(15).get(&url).call().ok().and_then(|r| r.into_json().ok()).unwrap_or_default()
    };
    let addresses = [
        "https://api.frankerfacez.com/v1/set/global".to_string(),
        "https://api.betterttv.net/3/cached/emotes/global".to_string(),
        "https://7tv.io/v3/emote-sets/global".to_string(),
        format!("https://api.frankerfacez.com/v1/room/id/{channel}"),
        format!("https://api.betterttv.net/3/cached/users/twitch/{channel}"),
        format!("https://7tv.io/v3/users/twitch/{channel}"),
    ];
    let [ffz, bttv, seventv, channel_ffz, channel_bttv, channel_7tv] = std::thread::scope(|scope| {
        addresses.map(|url| scope.spawn(move || get(url))).map(|answer| answer.join().unwrap_or_default())
    });
    // the later one wins when two services share a word
    let mut names = Names::new();
    for id in ffz["default_sets"].as_array().into_iter().flatten() {
        add_ffz(&mut names, &ffz["sets"][id.to_string()]);
    }
    add_bttv(&mut names, &bttv);
    add_7tv(&mut names, &seventv);
    for set in channel_ffz["sets"].as_object().into_iter().flat_map(|sets| sets.values()) {
        add_ffz(&mut names, set);
    }
    add_bttv(&mut names, &channel_bttv["channelEmotes"]);
    add_bttv(&mut names, &channel_bttv["sharedEmotes"]);
    add_7tv(&mut names, &channel_7tv["emote_set"]);
    names
}

pub(crate) fn picture(agent: &ureq::Agent, url: &str) -> Option<Arc<RenderImage>> {
    let mut bytes = Vec::new();
    agent.get(url).call().ok()?.into_reader().take(MAX_FILE as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= MAX_FILE).then(|| decode(&bytes))?
}

/// GPUI itself shows only the first frame of an animated WebP, which most of these emotes are.
fn decode(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let size = imagesize::blob_size(bytes).ok()?;
    if size.width == 0 || size.height == 0 || size.width > 512 || size.height > 512 {
        return None;
    }
    let file = Cursor::new(bytes);
    let animation = match image::guess_format(bytes).ok()? {
        ImageFormat::Gif => Some(GifDecoder::new(file).ok()?.into_frames()),
        ImageFormat::WebP => WebPDecoder::new(file).ok().filter(WebPDecoder::has_animation).map(|d| d.into_frames()),
        _ => None,
    };
    let mut frames = match animation {
        Some(animation) => {
            let most = (MAX_ANIMATION / 4 / (size.width * size.height)).max(1);
            let mut frames: Vec<Frame> = animation.take(most + 1).map_while(Result::ok).collect();
            if frames.len() > most {
                frames.truncate(1);
            }
            frames
        }
        None => vec![Frame::new(image::load_from_memory(bytes).ok()?.into_rgba8())],
    };
    for pixel in frames.iter_mut().flat_map(|f| f.buffer_mut().pixels_mut()) {
        pixel.0.swap(0, 2); // GPUI wants BGRA
    }
    (!frames.is_empty()).then(|| Arc::new(RenderImage::new(frames)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Rgba, RgbaImage, codecs::gif::GifEncoder};

    #[test]
    fn reads_the_lists_of_every_service() {
        let mut names = Names::new();
        add_ffz(&mut names, &serde_json::json!({"emoticons": [
            {"id": 28136, "name": "LilZ", "urls": {"1": "x", "2": "x"}}, {"id": 5, "name": "KEKW", "urls": {"1": "x"}}]}));
        assert_eq!(names["LilZ"], "https://cdn.frankerfacez.com/emote/28136/2");
        assert_eq!(names["KEKW"], "https://cdn.frankerfacez.com/emote/5/1");
        add_bttv(&mut names, &serde_json::json!([{"id": "55898e122612142e6aaa935b", "code": "KEKW"}]));
        assert_eq!(names["KEKW"], "https://cdn.betterttv.net/emote/55898e122612142e6aaa935b/2x.webp");
        add_7tv(&mut names, &serde_json::json!({"emotes": [{"id": "01F6", "name": "KEKW"}, {"id": "../x", "name": "zly"}]}));
        assert_eq!(names["KEKW"], "https://cdn.7tv.app/emote/01F6/2x.webp");
        add_7tv(&mut names, &Value::Null);
        assert_eq!(names.len(), 2);
    }

    #[test]
    fn decodes_animations_up_to_the_limit() {
        let gif = |frames: usize, side: u32| {
            let mut file = Vec::new();
            let mut encoder = GifEncoder::new(&mut file);
            for _ in 0..frames {
                let picture = RgbaImage::from_pixel(side, side, Rgba([255, 0, 0, 255]));
                encoder.encode_frame(Frame::from_parts(picture, 0, 0, Delay::from_numer_denom_ms(100, 1))).unwrap();
            }
            drop(encoder);
            file
        };
        let short = decode(&gif(3, 16)).unwrap();
        assert_eq!((short.frame_count(), short.as_bytes(0).unwrap()[..4].to_vec()), (3, vec![0, 0, 255, 255]));
        assert_eq!(decode(&gif(3, 500)).unwrap().frame_count(), 1);
        assert!(decode(&gif(1, 600)).is_none());
        assert!(decode(b"<html>").is_none());
    }
}
