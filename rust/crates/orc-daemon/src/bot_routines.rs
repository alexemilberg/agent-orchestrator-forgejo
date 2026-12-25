//! A bot's tools for its own routines: schedules of `kind` `bot` with the bot
//! as their session ([`crate::schedules`]). It sees and changes only its own,
//! also those the user made.

use std::str::FromStr;

use chrono::{DateTime, NaiveDateTime, TimeDelta, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::Value;

use crate::bots::{cut, tool};
use crate::envelope::ApiError;
use crate::schedules::{
    CreateInput, KIND_BOT, PatchInput, Schedules, next_cron_run, parse_cron, parse_timezone,
};

/// How many routines a bot can have before it makes no more by itself.
const MAX_ROUTINES: usize = 20;
/// The closest two runs of a routine a bot sets up can be. The user can set
/// up any.
const MIN_GAP: TimeDelta = TimeDelta::minutes(15);
/// How many coming runs are looked at for [`MIN_GAP`].
const RUNS_CHECKED: usize = 50;
/// How much of a routine's instructions the list shows.
const MAX_SHOWN: usize = 400;

/// Runs one of [`tools`] for a bot: the text it answers with, or what went
/// wrong. `None`: there is no such tool.
pub async fn call(
    schedules: &Schedules,
    bot: &str,
    name: &str,
    args: &Value,
) -> Option<Result<String, String>> {
    let text = |key: &str| {
        let value = args[key].as_str().unwrap_or("").trim();
        (!value.is_empty()).then(|| value.to_string())
    };
    let done = match name {
        "create_routine" => create(schedules, bot, &text).await,
        "list_routines" => list(schedules, bot).await,
        "change_routine" => change(schedules, bot, &text).await,
        "delete_routine" => {
            let id = text("routine").unwrap_or_default();
            match own(schedules, bot, &id).await {
                Ok(routine) => schedules
                    .delete(&id)
                    .await
                    .map(|()| format!("Deleted the routine {}.", routine["name"])),
                Err(e) => Err(e),
            }
        }
        _ => return None,
    };
    Some(done.map_err(|e| e.message))
}

async fn routines(schedules: &Schedules, bot: &str) -> Result<Vec<Value>, ApiError> {
    let mut all = schedules.list(Some(String::new())).await?;
    all.retain(|s| s["kind"] == KIND_BOT && s["sessionId"] == bot);
    Ok(all)
}

/// The bot's routine `id`.
async fn own(schedules: &Schedules, bot: &str, id: &str) -> Result<Value, ApiError> {
    let found = routines(schedules, bot).await?;
    found.into_iter().find(|s| s["id"] == id).ok_or_else(|| {
        ApiError::not_found(
            "SCHEDULE_NOT_FOUND",
            "You have no routine with that id. See list_routines.",
        )
    })
}

async fn create(
    schedules: &Schedules,
    bot: &str,
    text: &impl Fn(&str) -> Option<String>,
) -> Result<String, ApiError> {
    if routines(schedules, bot).await?.len() >= MAX_ROUTINES {
        return Err(ApiError::conflict(
            "TOO_MANY_ROUTINES",
            format!(
                "You already have {MAX_ROUTINES} routines. Delete one that is no longer needed."
            ),
        ));
    }
    let timezone = text("timezone").unwrap_or_default();
    let tz = parse_timezone(&timezone)?;
    let (cron, run_at) = (text("cron"), text("at"));
    if let Some(cron) = &cron {
        check_gap(cron, tz)?;
    }
    let made = schedules
        .create(CreateInput {
            kind: Some(KIND_BOT.into()),
            session_id: Some(bot.to_string()),
            name: text("title"),
            prompt: text("instructions").unwrap_or_default(),
            cron,
            run_at: run_at.map(|at| local_time(&at, tz)).transpose()?,
            timezone: Some(timezone),
            ..Default::default()
        })
        .await?;
    Ok(format!("Made the routine {}", describe(&made)))
}

async fn change(
    schedules: &Schedules,
    bot: &str,
    text: &impl Fn(&str) -> Option<String>,
) -> Result<String, ApiError> {
    let id = text("routine").unwrap_or_default();
    let before = own(schedules, bot, &id).await?;
    let timezone = text("timezone");
    let named = timezone.as_deref().or(before["timezone"].as_str());
    let tz = parse_timezone(named.unwrap_or("UTC"))?;
    let cron = text("cron");
    if let Some(cron) = &cron {
        check_gap(cron, tz)?;
    }
    let enabled = match text("state").as_deref() {
        None => None,
        Some("on") => Some(true),
        Some("off") => Some(false),
        Some(_) => {
            return Err(ApiError::bad_request(
                "INVALID_STATE",
                "state is \"on\" or \"off\".",
            ));
        }
    };
    let changed = schedules
        .patch(
            &id,
            PatchInput {
                name: text("title"),
                prompt: text("instructions"),
                cron,
                run_at: text("at").map(|at| local_time(&at, tz)).transpose()?,
                timezone,
                enabled,
                ..Default::default()
            },
        )
        .await?;
    Ok(format!("The routine is now {}", describe(&changed)))
}

async fn list(schedules: &Schedules, bot: &str) -> Result<String, ApiError> {
    let routines = routines(schedules, bot).await?;
    if routines.is_empty() {
        return Ok("There are no routines.".into());
    }
    let lines = routines.iter().map(|s| {
        let does = cut(s["prompt"].as_str().unwrap_or(""), MAX_SHOWN);
        format!("- {}\n  Does: {}", describe(s), does.replace('\n', "\n  "))
    });
    Ok(lines.collect::<Vec<_>>().join("\n"))
}

/// Its name, id, when it runs and when next, in its own timezone.
fn describe(s: &Value) -> String {
    let zone = s["timezone"].as_str().unwrap_or("UTC");
    let local = |at: &Value| -> Option<String> {
        let at: DateTime<Utc> = at.as_str()?.parse().ok()?;
        let at = at.with_timezone(&Tz::from_str(zone).ok()?);
        Some(at.format("%A %Y-%m-%d %H:%M").to_string())
    };
    let when = match s["cron"].as_str() {
        Some(cron) => format!("cron {cron}, {zone}"),
        None => format!("once, {zone}"),
    };
    let next = match local(&s["nextRunAt"]) {
        Some(at) => format!("runs next {at}"),
        None => "is off".into(),
    };
    format!(
        "{} (id {}; {when}): {next}",
        s["name"],
        s["id"].as_str().unwrap_or("")
    )
}

/// `2026-12-26 09:00` on the clock in `tz`.
fn local_time(text: &str, tz: Tz) -> Result<DateTime<Utc>, ApiError> {
    ["%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M", "%Y-%m-%dT%H:%M:%S"]
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(text, format).ok())
        .and_then(|at| tz.from_local_datetime(&at).earliest())
        .map(|at| at.with_timezone(&Utc))
        .ok_or_else(|| {
            ApiError::bad_request(
                "INVALID_TIME",
                format!("{text:?} is not a time such as \"2026-12-26 09:00\" that exists in {tz}."),
            )
        })
}

fn check_gap(cron: &str, tz: Tz) -> Result<(), ApiError> {
    let cron = parse_cron(cron)?;
    let mut last = None;
    let mut at = Utc::now();
    for _ in 0..RUNS_CHECKED {
        let Some(next) = next_cron_run(&cron, tz, at) else {
            break;
        };
        if last.is_some_and(|last| next - last < MIN_GAP) {
            return Err(ApiError::bad_request(
                "ROUTINE_TOO_OFTEN",
                "You can set up routines that run every 15 minutes at most. \
                 The user can set up one that runs more often, under Routines in the sidebar.",
            ));
        }
        last = Some(next);
        at = next;
    }
    Ok(())
}

/// A bot's tools for its routines.
pub fn tools() -> Vec<Value> {
    let routine = "The routine's id, from list_routines.";
    let cron = "When it runs over and over: a cron expression of five fields (minute hour day month \
                weekday), such as 0 8 * * 1-5 for weekdays at 8:00. Every 15 minutes at most.";
    let at = "When it runs once instead: a local time, such as 2026-12-26 09:00.";
    let does = "What each run does. It sees nothing of this conversation: write it to stand alone, as \
                for start_task.";
    vec![
        tool(
            "create_routine",
            "Set up work that happens by itself, over and over or once at a later time (a reminder is \
             one too). Each run is a background task, and its result comes to you as a message to tell \
             the user about. Give either cron or at. Only when the user wants it.",
            &[
                (
                    "title",
                    "What it is about, in a few words the user will recognize.",
                    true,
                ),
                ("instructions", does, true),
                ("cron", cron, false),
                ("at", at, false),
                (
                    "timezone",
                    "The user's timezone, such as Europe/Stockholm: their messages come with it.",
                    true,
                ),
            ],
        ),
        tool(
            "list_routines",
            "Your routines, with their ids, when they run and what they do.",
            &[],
        ),
        tool(
            "change_routine",
            "Change a routine: give what is to be different. Turn one off to pause it.",
            &[
                ("routine", routine, true),
                ("title", "A new title.", false),
                ("instructions", does, false),
                ("cron", cron, false),
                ("at", at, false),
                (
                    "timezone",
                    "Another timezone, such as Europe/Stockholm.",
                    false,
                ),
                ("state", "on or off.", false),
            ],
        ),
        tool(
            "delete_routine",
            "Delete a routine for good, when the user no longer wants it.",
            &[("routine", routine, true)],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_time_is_the_users() {
        let tz: Tz = "Europe/Stockholm".parse().unwrap();
        let at = Utc.with_ymd_and_hms(2026, 12, 26, 8, 0, 0).unwrap();
        assert_eq!(local_time("2026-12-26 09:00", tz).unwrap(), at);
        assert_eq!(local_time("2026-12-26T09:00", tz).unwrap(), at);
        // The clocks skip this hour.
        for bad in ["tomorrow", "2026-03-29 02:30", ""] {
            assert_eq!(local_time(bad, tz).unwrap_err().code, "INVALID_TIME");
        }
    }

    #[test]
    fn a_bot_cannot_make_a_routine_that_never_rests() {
        for often in ["* * * * *", "*/10 * * * *", "0,5 9 * * *"] {
            assert_eq!(
                check_gap(often, Tz::UTC).unwrap_err().code,
                "ROUTINE_TOO_OFTEN",
                "{often}"
            );
        }
        for fine in ["*/15 * * * *", "0 9 * * *", "0 0 29 2 *"] {
            assert!(check_gap(fine, Tz::UTC).is_ok(), "{fine}");
        }
        assert_eq!(check_gap("soon", Tz::UTC).unwrap_err().code, "INVALID_CRON");
    }
}
