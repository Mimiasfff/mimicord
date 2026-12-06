use mimicord::{client::{self, AppEvent, Client}, model::{Embed, Presence}, store::Store};
use serde_json::json;

#[test]
fn loads_profile_details_and_updates_the_cached_note() {
    let mut store = Store::default();
    store.on_guild_create(&json!({"id":"456", "name":"QA Server", "icon":"servericon"}));
    store.set_full_profile(
        "123",
        &json!({
            "user_profile": {"bio":"QA bio", "pronouns":"they/them", "banner":"banner", "accent_color":1234},
            "mutual_guilds":[{"id":"456"}],
            "badges":[{"icon":"sample_badge","description":"Test badge"},{"icon":"../invalid","description":"Ignored"}],
            "mutual_friends":[{"id":"789", "global_name":"Friend", "avatar":"avatar"}],
        }),
        Some("Original note".into()),
    );

    let profile = &store.full_profiles["123"];
    assert!(profile.loaded && profile.error.is_none());
    assert_eq!(profile.bio.as_deref(), Some("QA bio"));
    assert_eq!(profile.pronouns.as_deref(), Some("they/them"));
    assert_eq!(profile.banner.as_deref(), Some("banner"));
    assert_eq!(profile.accent_color, Some(1234));
    assert_eq!(profile.mutual_guilds[0].name, "QA Server");
    assert_eq!(profile.badges.len(), 1);
    assert_eq!(profile.badges[0].description, "Test badge");
    assert_eq!(profile.mutual_friends[0].name, "Friend");
    assert_eq!(profile.mutual_friends_count, 1);
    assert_eq!(profile.note.as_deref(), Some("Original note"));
    store.set_cached_note("123", Some("Revised note".into()));
    assert_eq!(store.full_profiles["123"].note.as_deref(), Some("Revised note"));
    store.set_cached_note("123", None);
    assert_eq!(store.full_profiles["123"].note, None);
}

#[test]
fn parses_custom_presence_emoji_and_rich_embed_fields() {
    let presence = Presence::from_json(&json!({
        "status":"idle", "activities":[{"type":4, "state":"In QA", "emoji":{"id":"123", "name":"sparkle", "animated":true}}]
    }));
    assert_eq!(presence.activity.as_deref(), Some("In QA"));
    let emoji = presence.custom_emoji.unwrap();
    assert_eq!(emoji.id, "123");
    assert!(emoji.animated);

    let embed: Embed = serde_json::from_value(json!({
        "type":"rich", "fields":[{"name":"Build","value":"0.1.7","inline":true},{"name":"Status","value":"QA"}],
        "footer":{"text":"Fixture footer"},
    })).unwrap();
    assert_eq!(embed.fields.len(), 2);
    assert!(embed.fields[0].inline);
    assert!(!embed.fields[1].inline);
    assert_eq!(embed.footer.unwrap().text, "Fixture footer");
}

#[test]
fn routes_server_mentions_to_the_right_avatar_and_channel() {
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let (events, _) = client::channel(None);
    // The queued gateway task never runs because this runtime is never driven.
    let mut app = Client::start("fixture-only".into(), false, events, rt.handle().clone()).unwrap();
    app.focused = false;
    app.store.on_ready(&json!({"user":{"id":"100", "username":"tester"}}));
    app.store.on_guild_create(&json!({
        "id":"200", "name":"QA Server", "channels":[{"id":"300","type":0,"name":"test"}],
    }));
    let mut message = json!({
        "id":"401", "channel_id":"300", "content":"Test ping",
        "author":{"id":"500", "username":"one", "avatar":"first"},
        "mentions":[{"id":"100", "username":"tester"}],
    });
    app.on_event(AppEvent::Dispatch { t:"MESSAGE_CREATE".into(), d:message.clone() });
    message["id"] = json!("402");
    message["author"] = json!({"id":"501", "username":"two", "avatar":"second"});
    message["mentions"] = json!([]);
    message["mention_everyone"] = json!(true);
    app.on_event(AppEvent::Dispatch { t:"MESSAGE_CREATE".into(), d:message });
    assert_eq!(app.notifications.len(), 2);
    assert!(app.notifications[0].avatar_url.contains("/500/first."));
    assert!(app.notifications[1].avatar_url.contains("/501/second."));
    assert_eq!(app.notifications[1].context.as_deref(), Some("#test · QA Server"));
}

#[test]
fn clearing_status_removes_the_old_local_text() {
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let (events, _) = client::channel(None);
    let mut app = Client::start("fixture-only".into(), false, events, rt.handle().clone()).unwrap();
    app.store.on_ready(&json!({"user":{"id":"100", "username":"tester"}}));

    app.set_custom_status(" QA status ");
    assert_eq!(app.store.presences["100"].activity.as_deref(), Some("QA status"));
    app.set_custom_status(" ");
    assert_eq!(app.my_custom_status, None);
    assert_eq!(app.store.presences["100"].activity, None);
}
