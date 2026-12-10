use crate::api::{Activity, Conversation, Message, Turn};

#[derive(Clone, Copy, Debug)]
pub enum Item<'a> {
    Message(&'a Message),
    Activity(&'a Activity),
    /// A note right after the last item of a turn that did not complete.
    TurnEnd(&'a Turn),
}

impl Item<'_> {
    #[cfg(test)]
    pub fn key(&self) -> String {
        match self {
            Item::Message(m) => m.id.clone(),
            Item::Activity(a) => a.id.clone(),
            Item::TurnEnd(t) => format!("end-{}", t.id),
        }
    }
}

/// Messages and activities in sequence order, plus a note right after the
/// last item of each turn that did not complete (failed, interrupted,
/// cancelled).
pub fn build(conversation: Option<&Conversation>) -> Vec<Item<'_>> {
    let Some(conversation) = conversation else {
        return Vec::new();
    };
    let mut items: Vec<(f64, Item<'_>)> = conversation
        .messages
        .iter()
        .map(|m| (m.sequence, Item::Message(m)))
        .chain(
            conversation
                .activities
                .iter()
                .map(|a| (a.sequence, Item::Activity(a))),
        )
        .collect();
    for turn in &conversation.turns {
        if !matches!(turn.state.as_str(), "failed" | "interrupted" | "cancelled") {
            continue;
        }
        let last = items
            .iter()
            .filter(|(_, item)| turn_of(item) == Some(turn.id.as_str()))
            .map(|(at, _)| *at)
            .fold(turn.anchor_sequence, f64::max);
        items.push((last + 0.5, Item::TurnEnd(turn)));
    }
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    items.into_iter().map(|(_, item)| item).collect()
}

fn turn_of<'a>(item: &Item<'a>) -> Option<&'a str> {
    match item {
        Item::Message(m) => m.turn_id.as_deref(),
        Item::Activity(a) => a.turn_id.as_deref(),
        Item::TurnEnd(t) => Some(&t.id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, sequence: f64, turn: &str) -> Message {
        Message {
            id: id.into(),
            sequence,
            role: "user".into(),
            text: id.into(),
            turn_id: Some(turn.into()),
            ..Default::default()
        }
    }

    fn act(id: &str, sequence: f64, turn: &str) -> Activity {
        Activity {
            id: id.into(),
            sequence,
            activity_kind: "command".into(),
            status: "completed".into(),
            summary: id.into(),
            turn_id: Some(turn.into()),
            ..Default::default()
        }
    }

    fn turn(id: &str, state: &str, anchor: f64) -> Turn {
        Turn {
            id: id.into(),
            state: state.into(),
            anchor_sequence: anchor,
            ..Default::default()
        }
    }

    fn keys(c: &Conversation) -> Vec<String> {
        build(Some(c)).iter().map(Item::key).collect()
    }

    #[test]
    fn is_empty_without_a_conversation() {
        assert!(build(None).is_empty());
    }

    #[test]
    fn interleaves_messages_and_activities_by_sequence() {
        let c = Conversation {
            turns: vec![turn("t1", "completed", 1.0)],
            messages: vec![msg("m1", 2.0, "t1"), msg("m3", 5.0, "t1")],
            activities: vec![act("a1", 3.0, "t1"), act("a2", 4.0, "t1")],
            ..Default::default()
        };
        assert_eq!(keys(&c), ["m1", "a1", "a2", "m3"]);
    }

    #[test]
    fn notes_a_turn_that_did_not_complete_after_its_last_item() {
        let c = Conversation {
            turns: vec![
                turn("t1", "interrupted", 1.0),
                turn("t2", "failed", 4.0),
                turn("t3", "completed", 6.0),
            ],
            messages: vec![
                msg("m1", 2.0, "t1"),
                msg("m2", 5.0, "t2"),
                msg("m3", 7.0, "t3"),
            ],
            activities: vec![act("a1", 3.0, "t1")],
            ..Default::default()
        };
        assert_eq!(keys(&c), ["m1", "a1", "end-t1", "m2", "end-t2", "m3"]);
    }

    #[test]
    fn places_the_note_at_the_anchor_when_the_turn_has_no_items() {
        let c = Conversation {
            turns: vec![turn("t1", "failed", 3.0)],
            messages: vec![msg("m0", 4.0, "x")],
            ..Default::default()
        };
        assert_eq!(keys(&c), ["end-t1", "m0"]);
    }
}
