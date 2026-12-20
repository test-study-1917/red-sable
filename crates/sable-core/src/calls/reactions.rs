use matrix_sdk::ruma::UserId;
use matrix_sdk::ruma::events::macros::EventContent;
use matrix_sdk::ruma::events::relation::Reference;
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation as _;

use super::membership::CallMember;

pub(crate) const MAX_AGE_MS: u64 = 30_000;

/// Element Call's in-call reaction, which relates to the sender's own call membership event.
#[derive(Clone, Debug, Deserialize, Serialize, EventContent)]
#[ruma_event(type = "io.element.call.reaction", kind = MessageLike)]
pub(crate) struct CallReactionEventContent {
    #[serde(rename = "m.relates_to")]
    pub(crate) relates_to: Reference,
    #[serde(default)]
    pub(crate) emoji: String,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(
        rename = "moe.sable.sound",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) sound: Option<String>,
}

pub(super) fn parse(
    value: serde_json::Value,
    age: Option<i64>,
    received: web_time::Instant,
) -> Option<OriginalSyncCallReactionEvent> {
    let content = value.get("content")?;
    if value.get("state_key").is_some()
        || value.pointer("/unsigned/redacted_because").is_some()
        || content.pointer("/m.relates_to/rel_type")?.as_str()? != "m.reference"
        || content.get(super::termination::TERMINATE).is_some()
        || content.get(super::termination::MODERATE).is_some()
    {
        return None;
    }
    let event = serde_json::from_value::<OriginalSyncCallReactionEvent>(value).ok()?;
    let sent = u64::from(event.origin_server_ts.get());
    let age = age.map_or_else(
        || crate::now_ms().abs_diff(sent),
        |age| age.max(0).unsigned_abs(),
    );
    (sent > 0 && u128::from(age) + received.elapsed().as_millis() <= u128::from(MAX_AGE_MS))
        .then_some(event)
}

pub(crate) struct AcceptedReaction {
    pub(crate) device_id: String,
    pub(crate) identity: String,
    pub(crate) created_ts: u64,
    pub(crate) emoji: String,
    pub(crate) sound: Option<String>,
}

pub(crate) fn accept(
    members: &[CallMember],
    sender: &UserId,
    content: &CallReactionEventContent,
) -> Option<AcceptedReaction> {
    let mut matches = members.iter().filter(|member| {
        member.user_id == sender
            && member.membership_event_id.as_deref() == Some(content.relates_to.event_id.as_str())
    });
    let member = matches.next()?;
    // A legacy state event can list several devices. Never guess which sent it.
    if matches.next().is_some() || (member.device_id.is_none() && member.member_id.is_none()) {
        return None;
    }
    let emoji = content.emoji.graphemes(true).next()?;
    if emoji.trim().is_empty() {
        return None;
    }
    Some(AcceptedReaction {
        device_id: member
            .device_id
            .as_ref()
            .map_or_else(String::new, ToString::to_string),
        identity: member.identity.clone(),
        created_ts: member.created_ts,
        emoji: emoji.to_owned(),
        sound: content
            .sound
            .clone()
            .filter(|sound| <&ruma::MxcUri>::from(sound.as_str()).is_valid()),
    })
}

#[cfg(test)]
#[path = "reactions_tests.rs"]
mod tests;
