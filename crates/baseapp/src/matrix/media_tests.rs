//! Exercise the real Matrix upload/download API against an in-process homeserver.
use super::*;
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::TcpListener,
    sync::atomic::{AtomicBool, Ordering},
};

#[path = "room_admin_tests.rs"]
mod room_admin_tests;

#[path = "receipt_tests.rs"]
mod receipt_tests;

#[path = "profile_tests.rs"]
mod profile_tests;

#[path = "unread_tests.rs"]
mod unread_tests;

#[path = "mute_tests.rs"]
mod mute_tests;

#[path = "sync_tests.rs"]
mod sync_tests;

fn decode_component(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut result = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(value) = u8::from_str_radix(&value[index + 1..index + 3], 16)
        {
            result.push(value);
            index += 3;
        } else {
            result.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(result).unwrap()
}

#[derive(Default)]
struct Traffic {
    sync_failures: usize,
    sync_unknown_token: bool,
    sync_paths: Vec<String>,
    push_requests: Vec<(String, String, serde_json::Value)>,
    reject_push: bool,
    room_previews: HashMap<String, serde_json::Value>,
    preview_requests: Vec<String>,
    public_room_previews: Vec<serde_json::Value>,
    hierarchy_pages: HashMap<String, serde_json::Value>,
    hierarchy_requests: Vec<String>,
    presence: Option<serde_json::Value>,
    profile: serde_json::Value,
    capabilities: Option<serde_json::Value>,
    profile_writes: Vec<(String, serde_json::Value)>,
    reject_profile_field: Option<String>,
    room_state: Option<Vec<serde_json::Value>>,
    admin_requests: Vec<(String, serde_json::Value)>,
    directory: String,
    reject_admin: bool,
    aliases: HashMap<String, String>,
    sync: Option<serde_json::Value>,
    state_writes: Vec<(String, serde_json::Value)>,
    uploads: Vec<(String, Vec<u8>)>,
    sent: Vec<serde_json::Value>,
    files: HashMap<String, Vec<u8>>,
    downloads: Vec<String>,
    slow_downloads: bool,
    reject_uploads: bool,
    created_rooms: usize,
    leaves: Vec<String>,
    reject_leaves: bool,
}

#[tokio::test]
async fn room_settings_save_for_admins_and_recheck_revoked_permissions() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let server = Server::new();
        let client = Client::builder().homeserver_url(&server.url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build().await.unwrap();
        let session: MatrixSession = serde_json::from_value(serde_json::json!({
            "user_id":"@tester:example.org", "device_id":"SETTINGS", "access_token":"test-token"
        })).unwrap();
        client.restore_session(session).await.unwrap();
        let id: OwnedRoomId = "!settings:example.org".parse().unwrap();
        let sync = |level: i64, token: &str| serde_json::json!({
            "next_batch":token,
            "rooms":{"join":{id.as_str():{
                "state":{"events":[
                    {"type":"m.room.create","state_key":"","event_id":"$create","sender":"@tester:example.org","origin_server_ts":1,"content":{"creator":"@tester:example.org","room_version":"11"}},
                    {"type":"m.room.member","state_key":"@tester:example.org","event_id":"$member","sender":"@tester:example.org","origin_server_ts":2,"content":{"membership":"join"}},
                    {"type":"m.room.power_levels","state_key":"","event_id":format!("$power{token}"),"sender":"@tester:example.org","origin_server_ts":3,"content":{"users":{"@tester:example.org":level},"state_default":50}},
                    {"type":"m.room.name","state_key":"","event_id":"$name","sender":"@tester:example.org","origin_server_ts":4,"content":{"name":"Old room"}}
                ]},
                "timeline":{"events":[],"limited":false,"prev_batch":"history"}
            }}}
        });
        server.traffic.lock().unwrap().sync = Some(sync(100, "admin"));
        client.sync_once(SyncSettings::default()).await.unwrap();
        let summary = summaries(&client).await.into_iter().find(|room| room.id == id).unwrap();
        assert!(summary.can_edit_name && summary.can_edit_topic);
        assert_eq!(summary.explicit_name.as_deref(), Some("Old room"));
        let (outbox, mut updates) = ui::unbounded();
        let shared = Arc::new(Shared::default());
        handle(&client, &outbox, &shared, Command::RoomSettings {
            room: id.clone(), name: Some("New room".into()), topic: Some("Room description".into()),
        }).await.unwrap();
        assert!(matches!(updates.next().await, Some(Update::RoomSettingsSaved { error: None, .. })));
        {
            let traffic = server.traffic.lock().unwrap();
            assert_eq!(traffic.state_writes.len(), 2);
            assert!(traffic.state_writes[0].0.contains("/m.room.name"));
            assert_eq!(traffic.state_writes[0].1["name"], "New room");
            assert!(traffic.state_writes[1].0.contains("/m.room.topic"));
            assert_eq!(traffic.state_writes[1].1["topic"], "Room description");
        }
        // The dialog may already be open when an administrator removes this role.
        server.traffic.lock().unwrap().sync = Some(sync(0, "revoked"));
        client.sync_once(SyncSettings::default()).await.unwrap();
        let summary = summaries(&client).await.into_iter().find(|room| room.id == id).unwrap();
        assert!(!summary.can_edit_name && !summary.can_edit_topic);
        handle(&client, &outbox, &shared, Command::RoomSettings {
            room: id, name: Some("Denied".into()), topic: None,
        }).await.unwrap();
        assert!(matches!(updates.next().await, Some(Update::Rooms(_))));
        assert!(matches!(updates.next().await, Some(Update::RoomSettingsSaved { error: Some(_), .. })));
        assert_eq!(server.traffic.lock().unwrap().state_writes.len(), 2);
    }).await.expect("Room settings integration test timed out");
}

#[tokio::test]
async fn leaving_a_space_keeps_child_rooms_joined_and_preserves_membership_on_failure() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let server = Server::new();
        let client = Client::builder()
            .homeserver_url(&server.url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        let session: MatrixSession = serde_json::from_value(serde_json::json!({
            "user_id":"@tester:example.org", "device_id":"SPACE", "access_token":"test-token"
        }))
        .unwrap();
        client.restore_session(session).await.unwrap();
        let mut request = create_room::v3::Request::new();
        request.creation_content =
            Some(serde_json::from_value(serde_json::json!({"type":"m.space"})).unwrap());
        let space = client.create_room(request).await.unwrap();
        let child = client
            .create_room(create_room::v3::Request::new())
            .await
            .unwrap();
        let (outbox, mut updates) = ui::unbounded();
        let shared = Arc::new(Shared::default());
        handle(
            &client,
            &outbox,
            &shared,
            Command::Leave(space.room_id().to_owned()),
        )
        .await
        .unwrap();
        assert_eq!(space.state(), RoomState::Left);
        assert_eq!(child.state(), RoomState::Joined);
        match updates.next().await.unwrap() {
            Update::Rooms(rooms) => {
                assert!(!rooms.iter().any(|room| room.id == space.room_id()));
                assert!(rooms.iter().any(|room| room.id == child.room_id()));
            }
            _ => panic!("Expected updated room list after leaving the space"),
        }
        assert_eq!(server.traffic.lock().unwrap().leaves.len(), 1);
        let another = client
            .create_room(create_room::v3::Request::new())
            .await
            .unwrap();
        server.traffic.lock().unwrap().reject_leaves = true;
        assert!(
            handle(
                &client,
                &outbox,
                &shared,
                Command::Leave(another.room_id().to_owned())
            )
            .await
            .is_err()
        );
        assert_eq!(another.state(), RoomState::Joined);
        assert_eq!(child.state(), RoomState::Joined);
    })
    .await
    .expect("Space removal test timed out");
}

#[tokio::test]
async fn cache_clear_removes_downloads_but_preserves_session_and_pending_uploads() {
    use matrix_sdk::media::store::IgnoreMediaRetentionPolicy;
    let server = Server::new();
    let client = Client::builder()
        .homeserver_url(&server.url)
        .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
        .build()
        .await
        .unwrap();
    let session: MatrixSession = serde_json::from_value(serde_json::json!({
        "user_id":"@tester:example.org", "device_id":"CACHE", "access_token":"test-token"
    }))
    .unwrap();
    client.restore_session(session).await.unwrap();
    let room = client
        .create_room(create_room::v3::Request::new())
        .await
        .unwrap();
    let policy = cache_policy();
    client
        .media()
        .set_media_retention_policy(policy)
        .await
        .unwrap();
    let downloaded = MediaRequestParameters {
        source: MediaSource::Plain("mxc://example.org/downloaded".into()),
        format: MediaFormat::File,
    };
    let pending = MediaRequestParameters {
        source: MediaSource::Plain("mxc://example.org/pending".into()),
        format: MediaFormat::File,
    };
    let poster = video_preview_request(&downloaded.source);
    {
        let store = client.media_store().lock().await.unwrap();
        store
            .add_media_content(&downloaded, vec![1, 2, 3], IgnoreMediaRetentionPolicy::No)
            .await
            .unwrap();
        store
            .add_media_content(&poster, vec![4, 5, 6], IgnoreMediaRetentionPolicy::No)
            .await
            .unwrap();
        store
            .add_media_content(&pending, vec![7, 8, 9], IgnoreMediaRetentionPolicy::Yes)
            .await
            .unwrap();
    }
    clear_media_cache(&client, &Shared::default())
        .await
        .unwrap();
    let store = client.media_store().lock().await.unwrap();
    assert!(
        store
            .get_media_content(&downloaded)
            .await
            .unwrap()
            .is_none()
    );
    assert!(store.get_media_content(&poster).await.unwrap().is_none());
    assert_eq!(
        store.get_media_content(&pending).await.unwrap(),
        Some(vec![7, 8, 9])
    );
    assert_eq!(store.media_retention_policy(), policy);
    assert_eq!(client.user_id().unwrap().as_str(), "@tester:example.org");
    assert!(client.get_room(room.room_id()).is_some());
}

struct Server {
    url: String,
    traffic: Arc<Mutex<Traffic>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Server {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let traffic = Arc::new(Mutex::new(Traffic::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let captured = traffic.clone();
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                let (mut stream, _) = match listener.accept() {
                    Ok(stream) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buffer = [0u8; 8192];
                let header_end = loop {
                    let count = stream.read(&mut buffer).unwrap();
                    if count == 0 {
                        break None;
                    }
                    request.extend_from_slice(&buffer[..count]);
                    if let Some(end) = request.windows(4).position(|b| b == b"\r\n\r\n") {
                        break Some(end + 4);
                    }
                };
                let Some(header_end) = header_end else {
                    continue;
                };
                let header = String::from_utf8_lossy(&request[..header_end]).to_string();
                let length = header
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|n| n.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                while request.len() < header_end + length {
                    let count = stream.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&buffer[..count]);
                }
                let path = header
                    .lines()
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap();
                let mut traffic = captured.lock().unwrap();
                let mut status = "200 OK";
                let mut content_type = "application/json";
                let response = if path.contains("/pushrules/") {
                    let method = header.split_whitespace().next().unwrap().to_owned();
                    let body = serde_json::from_slice(&request[header_end..header_end + length])
                        .unwrap_or(serde_json::Value::Null);
                    traffic.push_requests.push((method, path.to_owned(), body));
                    if traffic.reject_push {
                        status = "403 Forbidden";
                        br#"{"errcode":"M_FORBIDDEN","error":"Notifications rejected"}"#.to_vec()
                    } else {
                        b"{}".to_vec()
                    }
                } else if path.contains("/hierarchy") {
                    traffic.hierarchy_requests.push(path.to_owned());
                    let token = path
                        .split_once('?')
                        .into_iter()
                        .flat_map(|(_, query)| query.split('&'))
                        .find_map(|parameter| parameter.strip_prefix("from="))
                        .map(|token| decode_component(&token.replace('+', " ")))
                        .unwrap_or_default();
                    if let Some(page) = traffic.hierarchy_pages.get(&token) {
                        serde_json::to_vec(page).unwrap()
                    } else {
                        status = "403 Forbidden";
                        br#"{"errcode":"M_FORBIDDEN","error":"Space not accessible"}"#.to_vec()
                    }
                } else if path.contains("/summary") || path.contains("/room_summary/") {
                    traffic.preview_requests.push(path.to_owned());
                    let encoded = path
                        .split("/rooms/")
                        .nth(1)
                        .and_then(|suffix| suffix.split('/').next())
                        .or_else(|| {
                            path.split("/room_summary/")
                                .nth(1)
                                .map(|suffix| suffix.split('?').next().unwrap())
                        });
                    let id = encoded.map(decode_component).unwrap_or_default();
                    if let Some(preview) = traffic.room_previews.get(&id) {
                        serde_json::to_vec(preview).unwrap()
                    } else {
                        status = "404 Not Found";
                        br#"{"errcode":"M_UNRECOGNIZED","error":"No room summary"}"#.to_vec()
                    }
                } else if path.contains("/publicRooms") {
                    traffic.preview_requests.push(path.to_owned());
                    serde_json::to_vec(&serde_json::json!({"chunk":traffic.public_room_previews}))
                        .unwrap()
                } else if path.contains("/capabilities") {
                    serde_json::to_vec(&serde_json::json!({"capabilities":traffic.capabilities.clone().unwrap_or_else(|| serde_json::json!({}))})).unwrap()
                } else if path.contains("/presence/") {
                    if let Some(presence) = &traffic.presence {
                        serde_json::to_vec(presence).unwrap()
                    } else {
                        status = "403 Forbidden";
                        br#"{"errcode":"M_FORBIDDEN","error":"Presence not shared"}"#.to_vec()
                    }
                } else if let Some((_, suffix)) = path.split_once("/profile/") {
                    let field = suffix
                        .split_once('/')
                        .map(|(_, field)| decode_component(field.split('?').next().unwrap()));
                    if let Some(field) = field {
                        if header.starts_with("GET ") {
                            let mut body = serde_json::Map::new();
                            if let Some(value) = traffic.profile.get(&field) {
                                body.insert(field.clone(), value.clone());
                            }
                            serde_json::to_vec(&body).unwrap()
                        } else if traffic.reject_profile_field.as_ref() == Some(&field) {
                            status = "403 Forbidden";
                            br#"{"errcode":"M_FORBIDDEN","error":"Profile field disabled"}"#
                                .to_vec()
                        } else {
                            if !traffic.profile.is_object() {
                                traffic.profile = serde_json::json!({});
                            }
                            if header.starts_with("DELETE ") {
                                traffic.profile.as_object_mut().unwrap().remove(&field);
                                traffic
                                    .profile_writes
                                    .push((field, serde_json::Value::Null));
                            } else {
                                let body: serde_json::Value = serde_json::from_slice(
                                    &request[header_end..header_end + length],
                                )
                                .unwrap();
                                traffic.profile[&field] = body[&field].clone();
                                traffic.profile_writes.push((field, body));
                            }
                            b"{}".to_vec()
                        }
                    } else {
                        if traffic.profile.is_object() {
                            serde_json::to_vec(&traffic.profile).unwrap()
                        } else {
                            b"{}".to_vec()
                        }
                    }
                } else if path.contains("/keys/upload") {
                    br#"{"one_time_key_counts":{"signed_curve25519":50}}"#.to_vec()
                } else if let Some((_, alias)) = path.split_once("/directory/room/") {
                    let alias = decode_component(alias);
                    if header.starts_with("PUT ") {
                        let body: serde_json::Value =
                            serde_json::from_slice(&request[header_end..header_end + length])
                                .unwrap();
                        traffic
                            .aliases
                            .insert(alias, body["room_id"].as_str().unwrap().to_owned());
                        b"{}".to_vec()
                    } else if header.starts_with("DELETE ") {
                        traffic.aliases.remove(&alias);
                        b"{}".to_vec()
                    } else if let Some(id) = traffic.aliases.get(&alias) {
                        serde_json::to_vec(
                            &serde_json::json!({"room_id":id,"servers":["example.org"]}),
                        )
                        .unwrap()
                    } else {
                        status = "404 Not Found";
                        br#"{"errcode":"M_NOT_FOUND","error":"No alias"}"#.to_vec()
                    }
                } else if path.contains("/directory/list/room/") {
                    if header.starts_with("PUT ") {
                        let body: serde_json::Value =
                            serde_json::from_slice(&request[header_end..header_end + length])
                                .unwrap();
                        traffic.directory = body["visibility"].as_str().unwrap().to_owned();
                        b"{}".to_vec()
                    } else {
                        serde_json::to_vec(&serde_json::json!({"visibility":if traffic.directory.is_empty() { "private" } else { &traffic.directory }})).unwrap()
                    }
                } else if ["/invite", "/kick", "/ban", "/unban"]
                    .iter()
                    .any(|suffix| path.ends_with(suffix))
                {
                    traffic.admin_requests.push((
                        path.to_owned(),
                        serde_json::from_slice(&request[header_end..header_end + length]).unwrap(),
                    ));
                    if traffic.reject_admin {
                        status = "403 Forbidden";
                        br#"{"errcode":"M_FORBIDDEN","error":"Denied"}"#.to_vec()
                    } else {
                        b"{}".to_vec()
                    }
                } else if path.contains("/sync")
                    && (traffic.sync_failures > 0 || traffic.sync_unknown_token)
                {
                    traffic.sync_paths.push(path.to_owned());
                    if traffic.sync_unknown_token {
                        status = "401 Unauthorized";
                        br#"{"errcode":"M_UNKNOWN_TOKEN","error":"Session expired"}"#.to_vec()
                    } else {
                        traffic.sync_failures -= 1;
                        status = "503 Service Unavailable";
                        br#"{"errcode":"M_UNKNOWN","error":"Temporary outage"}"#.to_vec()
                    }
                } else if path.contains("/sync") {
                    traffic.sync_paths.push(path.to_owned());
                    let sync = traffic
                        .sync
                        .take()
                        .unwrap_or_else(|| serde_json::json!({"next_batch":"empty"}));
                    if let Some(rooms) = sync["rooms"]["join"].as_object()
                        && let Some(events) = rooms
                            .values()
                            .find_map(|room| room["state"]["events"].as_array())
                    {
                        traffic.room_state = Some(events.clone());
                    }
                    serde_json::to_vec(&sync).unwrap()
                } else if path.contains("/state/") && header.starts_with("PUT ") {
                    let suffix = path.split_once("/state/").unwrap().1;
                    let (kind, key) = suffix.split_once('/').unwrap_or((suffix, ""));
                    let kind = decode_component(kind);
                    let key = decode_component(key);
                    let content: serde_json::Value =
                        serde_json::from_slice(&request[header_end..header_end + length]).unwrap();
                    if let Some(state) = &mut traffic.room_state {
                        state.retain(|event| event["type"] != kind || event["state_key"] != key);
                        state.push(serde_json::json!({"type":kind,"state_key":key,"content":content,"event_id":"$updated","sender":"@tester:example.org","origin_server_ts":10}));
                    }
                    traffic.state_writes.push((
                        path.to_owned(),
                        serde_json::from_slice(&request[header_end..header_end + length]).unwrap(),
                    ));
                    serde_json::to_vec(&serde_json::json!({"event_id":format!("$state{}", traffic.state_writes.len())})).unwrap()
                } else if path.contains("/upload") && traffic.reject_uploads {
                    status = "403 Forbidden";
                    br#"{"errcode":"M_FORBIDDEN","error":"Uploads disabled"}"#.to_vec()
                } else if path.contains("/upload") {
                    let id = format!("file{}", traffic.uploads.len());
                    let mime = header
                        .lines()
                        .find_map(|line| {
                            line.split_once(':')
                                .filter(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                                .map(|(_, value)| value.trim().to_owned())
                        })
                        .unwrap();
                    let body = request[header_end..header_end + length].to_vec();
                    traffic.files.insert(id.clone(), body.clone());
                    traffic.uploads.push((mime, body));
                    serde_json::to_vec(
                        &serde_json::json!({"content_uri":format!("mxc://example.org/{id}")}),
                    )
                    .unwrap()
                } else if path.contains("/download/") {
                    let id = path.split('?').next().unwrap().rsplit('/').next().unwrap();
                    traffic.downloads.push(id.to_owned());
                    match traffic.files.get(id) {
                        Some(bytes) => {
                            content_type = "application/octet-stream";
                            bytes.clone()
                        }
                        None => {
                            status = "404 Not Found";
                            br#"{"errcode":"M_NOT_FOUND","error":"Missing"}"#.to_vec()
                        }
                    }
                } else if path.contains("/send/m.room.message/") {
                    let body =
                        serde_json::from_slice(&request[header_end..header_end + length]).unwrap();
                    traffic.sent.push(body);
                    br#"{"event_id":"$sent:example.org"}"#.to_vec()
                } else if path.contains("/config") {
                    br#"{"m.upload.size":20971520}"#.to_vec()
                } else if path.contains("/createRoom") {
                    let id = if traffic.created_rooms == 0 {
                        "!media:example.org".to_owned()
                    } else {
                        format!("!room-{}:example.org", traffic.created_rooms)
                    };
                    traffic.created_rooms += 1;
                    serde_json::to_vec(&serde_json::json!({"room_id":id})).unwrap()
                } else if path.split('?').next().unwrap().ends_with("/leave") {
                    traffic.leaves.push(path.to_owned());
                    if traffic.reject_leaves {
                        status = "400 Bad Request";
                        br#"{"errcode":"M_UNKNOWN","error":"Leaving unavailable"}"#.to_vec()
                    } else {
                        b"{}".to_vec()
                    }
                } else if path.contains("/state/") {
                    let suffix = path.split_once("/state/").unwrap().1;
                    let (kind, key) = suffix.split_once('/').unwrap_or((suffix, ""));
                    let kind = decode_component(kind);
                    let key = decode_component(key.split('?').next().unwrap());
                    if let Some(event) = traffic.room_state.as_ref().and_then(|state| {
                        state
                            .iter()
                            .find(|event| event["type"] == kind && event["state_key"] == key)
                    }) {
                        serde_json::to_vec(&event["content"]).unwrap()
                    } else {
                        status = "404 Not Found";
                        br#"{"errcode":"M_NOT_FOUND","error":"No state"}"#.to_vec()
                    }
                } else if path.contains("/state") {
                    serde_json::to_vec(&traffic.room_state.as_deref().unwrap_or_default()).unwrap()
                } else if path.contains("/members") {
                    br#"{"chunk":[]}"#.to_vec()
                } else {
                    b"{}".to_vec()
                };
                let slow = traffic.slow_downloads && path.contains("/download/");
                drop(traffic);
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", response.len()).unwrap();
                if slow {
                    for chunk in response.chunks(16 * 1024) {
                        if stream.write_all(chunk).is_err() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(40));
                    }
                } else {
                    stream.write_all(&response).ok();
                }
            }
        });
        Self {
            url,
            traffic,
            stop,
            thread: Some(thread),
        }
    }
}

#[tokio::test]
async fn uploads_video_thumbnail_and_downloads_preview_and_original() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let server = Server::new();
        let client = Client::builder()
            .homeserver_url(&server.url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        let session: MatrixSession = serde_json::from_value(serde_json::json!({
            "user_id":"@tester:example.org", "device_id":"MEDIA", "access_token":"test-token"
        }))
        .unwrap();
        client.restore_session(session).await.unwrap();
        let room = client
            .create_room(create_room::v3::Request::new())
            .await
            .unwrap();
        let bytes = include_bytes!("../../tests/media/clip.mp4").to_vec();
        let info = super::super::playback::inspect(&bytes, "video/mp4").unwrap();
        let expected_poster = info.thumbnail.as_ref().unwrap().bytes.clone();
        let (outbox, mut updates) = ui::unbounded();
        let shared = Arc::new(Shared::default());
        handle(
            &client,
            &outbox,
            &shared,
            Command::Picture {
                room: room.room_id().to_owned(),
                name: "clip.mp4".into(),
                mime: "video/mp4".into(),
                bytes: bytes.clone(),
                width: info.width,
                height: info.height,
                caption: "A video caption".into(),
                duration: info.duration,
                thumbnail: info.thumbnail,
                local: 1,
                reply: None,
                thread: None,
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            updates.next().await,
            Some(Update::Sent { event: Some(_), .. })
        ));
        let sent = {
            let traffic = server.traffic.lock().unwrap();
            assert_eq!(traffic.uploads.len(), 2);
            assert!(
                traffic
                    .uploads
                    .iter()
                    .any(|(mime, body)| mime == "video/mp4" && body == &bytes)
            );
            assert!(
                traffic
                    .uploads
                    .iter()
                    .any(|(mime, body)| mime == "image/jpeg" && body == &expected_poster)
            );
            traffic.sent.last().unwrap().clone()
        };
        assert_eq!(sent["msgtype"], "m.video");
        assert_eq!(sent["info"]["w"], 64);
        assert_eq!(sent["info"]["h"], 48);
        assert_eq!(sent["info"]["thumbnail_info"]["mimetype"], "image/jpeg");
        let message: MessageType = serde_json::from_value(sent).unwrap();
        let (_, caption, _, picture) = describe(&message);
        assert!(!caption.is_empty());
        let picture = picture.unwrap();
        handle(
            &client,
            &outbox,
            &shared,
            Command::VideoPreview {
                key: picture.key.clone(),
                source: picture.source.clone(),
                thumbnail: picture.thumbnail,
            },
        )
        .await
        .unwrap();
        match updates.next().await.unwrap() {
            Update::VideoPreview {
                thumbnail: Some(poster),
                bytes: None,
                ..
            } => assert_eq!(poster, expected_poster),
            _ => panic!("Expected advertised preview without downloading the video"),
        }
        client
            .media()
            .remove_media_content(&video_preview_request(&picture.source))
            .await
            .unwrap();
        handle(
            &client,
            &outbox,
            &shared,
            Command::VideoPreview {
                key: picture.key.clone(),
                source: picture.source.clone(),
                thumbnail: Some(MediaSource::Plain("mxc://example.org/missing".into())),
            },
        )
        .await
        .unwrap();
        match updates.next().await.unwrap() {
            Update::VideoPreview {
                thumbnail: Some(poster),
                bytes: None,
                ..
            } => {
                assert_eq!(poster, expected_poster);
            }
            _ => panic!("Expected native fallback preview without retaining the video in RAM"),
        }
        let downloads = server.traffic.lock().unwrap().downloads.len();
        handle(
            &client,
            &outbox,
            &shared,
            Command::VideoPreview {
                key: picture.key.clone(),
                source: picture.source.clone(),
                thumbnail: None,
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            updates.next().await,
            Some(Update::VideoPreview {
                thumbnail: Some(_),
                bytes: None,
                ..
            })
        ));
        assert_eq!(
            server.traffic.lock().unwrap().downloads.len(),
            downloads,
            "Cached video previews must not download the original again"
        );
        handle(
            &client,
            &outbox,
            &shared,
            Command::Fetch {
                key: picture.key,
                source: picture.source,
                size: None,
            },
        )
        .await
        .unwrap();
        match updates.next().await.unwrap() {
            Update::Media {
                bytes: Some(original),
                ..
            } => assert_eq!(original, bytes),
            _ => panic!("Expected original playable bytes"),
        }
        assert_eq!(
            server.traffic.lock().unwrap().downloads.len(),
            downloads,
            "Opening a video after its preview must reuse the SDK cache"
        );
        // Every advertised container/extension uses the same real SDK upload path.
        for (name, data) in [
            (
                "clip.m4v",
                include_bytes!("../../tests/media/clip.m4v").as_slice(),
            ),
            (
                "clip.mov",
                include_bytes!("../../tests/media/clip.mov").as_slice(),
            ),
            (
                "clip.mkv",
                include_bytes!("../../tests/media/clip.mkv").as_slice(),
            ),
            (
                "clip.webm",
                include_bytes!("../../tests/media/clip.webm").as_slice(),
            ),
            (
                "tone.mp3",
                include_bytes!("../../tests/media/tone.mp3").as_slice(),
            ),
            (
                "tone.m4a",
                include_bytes!("../../tests/media/tone.m4a").as_slice(),
            ),
            (
                "tone.aac",
                include_bytes!("../../tests/media/tone.aac").as_slice(),
            ),
            (
                "tone.wav",
                include_bytes!("../../tests/media/tone.wav").as_slice(),
            ),
            (
                "tone.flac",
                include_bytes!("../../tests/media/tone.flac").as_slice(),
            ),
            (
                "tone.ogg",
                include_bytes!("../../tests/media/tone.ogg").as_slice(),
            ),
            (
                "tone.oga",
                include_bytes!("../../tests/media/tone.ogg").as_slice(),
            ),
        ] {
            let mime = super::super::playback::mime(name).unwrap();
            let info = super::super::playback::inspect(data, mime).unwrap();
            handle(
                &client,
                &outbox,
                &shared,
                Command::Picture {
                    room: room.room_id().to_owned(),
                    name: name.into(),
                    mime: mime.into(),
                    bytes: data.to_vec(),
                    width: info.width,
                    height: info.height,
                    duration: info.duration,
                    thumbnail: info.thumbnail,
                    caption: String::new(),
                    local: 2,
                    reply: None,
                    thread: None,
                },
            )
            .await
            .unwrap();
            assert!(
                matches!(
                    updates.next().await,
                    Some(Update::Sent { event: Some(_), .. })
                ),
                "{name}"
            );
            let traffic = server.traffic.lock().unwrap();
            let sent = traffic.sent.last().unwrap();
            assert_eq!(
                sent["msgtype"],
                if mime.starts_with("video/") {
                    "m.video"
                } else {
                    "m.audio"
                },
                "{name}"
            );
            assert_eq!(sent["info"]["mimetype"], mime, "{name}");
            assert_eq!(sent["info"]["size"], data.len(), "{name}");
            assert!(
                traffic
                    .uploads
                    .iter()
                    .any(|(uploaded_mime, bytes)| uploaded_mime == mime && bytes == data),
                "{name}"
            );
        }
        for (format, mime) in [
            (image::ImageFormat::Png, "image/png"),
            (image::ImageFormat::Jpeg, "image/jpeg"),
            (image::ImageFormat::Gif, "image/gif"),
            (image::ImageFormat::WebP, "image/webp"),
            (image::ImageFormat::Bmp, "image/bmp"),
        ] {
            let mut data = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(16, 12)
                .write_to(&mut data, format)
                .unwrap();
            let bytes = data.into_inner();
            assert!(super::super::sniff(&bytes).is_some());
            assert_eq!(super::super::measure(&bytes), (16, 12));
            handle(
                &client,
                &outbox,
                &shared,
                Command::Picture {
                    room: room.room_id().to_owned(),
                    name: format!("still.{}", format.extensions_str()[0]),
                    mime: mime.into(),
                    bytes: bytes.clone(),
                    width: 16,
                    height: 12,
                    duration: None,
                    thumbnail: None,
                    caption: String::new(),
                    local: 3,
                    reply: None,
                    thread: None,
                },
            )
            .await
            .unwrap();
            assert!(matches!(
                updates.next().await,
                Some(Update::Sent { event: Some(_), .. })
            ));
            let traffic = server.traffic.lock().unwrap();
            let sent = traffic.sent.last().unwrap();
            assert_eq!(sent["msgtype"], "m.image");
            assert_eq!(sent["info"]["mimetype"], mime);
        }
        server.traffic.lock().unwrap().reject_uploads = true;
        let failed = handle(
            &client,
            &outbox,
            &shared,
            Command::Picture {
                room: room.room_id().to_owned(),
                name: "failed.mp4".into(),
                mime: "video/mp4".into(),
                bytes,
                width: 64,
                height: 48,
                duration: None,
                thumbnail: None,
                caption: String::new(),
                local: 99,
                reply: None,
                thread: None,
            },
        )
        .await;
        assert!(failed.is_err());
        assert!(matches!(
            updates.next().await,
            Some(Update::Sent {
                local: 99,
                event: None,
                ..
            })
        ));
        handle(
            &client,
            &outbox,
            &shared,
            Command::VideoPreview {
                key: "missing-preview".into(),
                source: MediaSource::Plain("mxc://example.org/missing-video".into()),
                thumbnail: None,
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            updates.next().await,
            Some(Update::VideoPreview {
                bytes: None,
                thumbnail: None,
                ..
            })
        ));
    })
    .await
    .expect("Media API integration test timed out");
}

#[tokio::test]
async fn space_discovery_loads_child_names_across_pages_without_joining() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let server = Server::new();
        let client = Client::builder().homeserver_url(&server.url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11]).build().await.unwrap();
        let session: MatrixSession = serde_json::from_value(serde_json::json!({
            "user_id":"@tester:example.org", "device_id":"NAMES", "access_token":"test-token"
        })).unwrap();
        client.restore_session(session).await.unwrap();
        let entry = |id: &str, name: Option<&str>, alias: Option<&str>| serde_json::json!({
            "room_id":id, "name":name, "canonical_alias":alias, "num_joined_members":2,
            "world_readable":false, "guest_can_join":false, "join_rule":"public", "children_state":[]
        });
        {
            let mut traffic = server.traffic.lock().unwrap();
            traffic.hierarchy_pages.insert(String::new(), serde_json::json!({
                "next_batch":"page two", "rooms":[
                    entry("!parent:example.org", Some("Parent"), None),
                    entry("!child:example.org", Some("Hackerspace Toruń"), None)
                ]
            }));
            traffic.hierarchy_pages.insert("page two".into(), serde_json::json!({"rooms":[
                entry("!alias:example.org", Some("  "), Some("#hackers:example.org")),
                entry("!private:example.org", None, None)
            ]}));
        }
        let parent: OwnedRoomId = "!parent:example.org".parse().unwrap();
        let (outbox, mut updates) = ui::unbounded();
        handle(&client, &outbox, &Arc::new(Shared::default()), Command::LoadSpaceNames(parent.clone())).await.unwrap();
        let Some(Update::SpaceNames { user, names }) = updates.next().await else { panic!("Expected discovery names"); };
        assert_eq!(user.as_str(), "@tester:example.org");
        assert_eq!(names, vec![
            ("!child:example.org".parse::<OwnedRoomId>().unwrap(), "Hackerspace Toruń".into()),
            ("!alias:example.org".parse::<OwnedRoomId>().unwrap(), "#hackers:example.org".into()),
        ]);
        assert!(client.rooms().is_empty());
        {
            let traffic = server.traffic.lock().unwrap();
            assert_eq!(traffic.hierarchy_requests.len(), 2);
            assert!(traffic.hierarchy_requests.iter().all(|request| request.contains("max_depth=1")));
            assert!(traffic.hierarchy_requests[1].contains("from=page%20two") || traffic.hierarchy_requests[1].contains("from=page+two"));
        }
        // A forbidden later page must not discard names already discovered.
        server.traffic.lock().unwrap().hierarchy_pages.remove("page two");
        assert_eq!(space_names(&client, &parent, None).await.len(), 1);
        // Failure on the first page is non-fatal and leaves the UI's ID fallback available.
        server.traffic.lock().unwrap().hierarchy_pages.clear();
        assert!(space_names(&client, &parent, None).await.is_empty());
    }).await.expect("Space discovery test timed out");
}

#[tokio::test]
async fn child_previews_recover_names_when_space_hierarchy_is_unavailable() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let (server, client, parent) = room_admin_tests::setup(true).await;
        let child: OwnedRoomId = "!foreign:remote.org".parse().unwrap();
        let directory_child: OwnedRoomId = "!directory:remote.org".parse().unwrap();
        let private: OwnedRoomId = "!private:remote.org".parse().unwrap();
        let removed: OwnedRoomId = "!removed:remote.org".parse().unwrap();
        let events = [&child, &directory_child, &private, &removed, &parent].into_iter().map(|id| serde_json::json!({
            "type":"m.space.child", "state_key":id.as_str(), "event_id":format!("$link{id}"),
            "sender":"@tester:example.org", "origin_server_ts":2,
            "content":{"via":if id == &removed { vec![] } else { vec!["routing.example.org"] }}
        })).collect::<Vec<_>>();
        {
            let mut traffic = server.traffic.lock().unwrap();
            traffic.sync = Some(serde_json::json!({"next_batch":"child-previews", "rooms":{"join":{
                parent.as_str():{"state":{"events":events}, "timeline":{"events":[],"limited":false}}
            }}}));
            traffic.room_previews.insert(child.to_string(), serde_json::json!({
                "room_id":child, "name":"Hackerspace Warszawa", "num_joined_members":2,
                "world_readable":false, "guest_can_join":false, "join_rule":"public", "membership":"leave"
            }));
            traffic.room_previews.insert(private.to_string(), serde_json::json!({
                "room_id":private, "num_joined_members":2, "world_readable":false,
                "guest_can_join":false, "join_rule":"invite", "membership":"leave"
            }));
            traffic.public_room_previews.push(serde_json::json!({
                "room_id":directory_child, "name":"Hackerspace Kraków", "num_joined_members":2,
                "world_readable":false, "guest_can_join":false, "join_rule":"public"
            }));
        }
        client.sync_once(SyncSettings::default()).await.unwrap();
        let (outbox, mut updates) = ui::unbounded();
        let names = space_names(&client, &parent, Some(&outbox)).await.into_iter().collect::<HashMap<_, _>>();
        assert_eq!(names.get(&child).map(String::as_str), Some("Hackerspace Warszawa"));
        assert_eq!(names.get(&directory_child).map(String::as_str), Some("Hackerspace Kraków"));
        assert_eq!(names.len(), 2);
        // Publish results as they arrive so slow or unnamed children don't hold up the list.
        for _ in 0..2 {
            let Some(Update::SpaceNames { user, names }) = updates.next().await else { panic!("Expected preview name update"); };
            assert_eq!(user.as_str(), "@tester:example.org");
            assert_eq!(names.len(), 1);
        }
        assert_eq!(client.rooms().len(), 1);
        let traffic = server.traffic.lock().unwrap();
        assert_eq!(traffic.hierarchy_requests.len(), 1);
        assert!(traffic.preview_requests.iter().any(|path| path.contains("/publicRooms") && path.contains("routing.example.org")));
        assert!(traffic.preview_requests.iter().filter(|path| path.contains("/summary") || path.contains("/room_summary/"))
            .all(|path| path.contains("routing.example.org")));
        assert!(!traffic.preview_requests.iter().any(|path| path.contains("removed")));
        assert!(traffic.state_writes.is_empty());
    }).await.expect("Child room preview test timed out");
}

#[tokio::test]
async fn mentions_survive_message_thread_edit_and_attachment_sending() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let (server, client, room) = room_admin_tests::setup(false).await;
        let (outbox, _updates) = ui::unbounded();
        let shared = Arc::new(Shared::default());
        let body = "Hej [@Member](https://matrix.to/#/@member:example.org)".to_owned();
        handle(
            &client,
            &outbox,
            &shared,
            Command::Send {
                room: room.clone(),
                body: body.clone(),
                local: 1,
                reply: Some((
                    "$original".parse().unwrap(),
                    "@author:example.org".parse().unwrap(),
                )),
                thread: None,
            },
        )
        .await
        .unwrap();
        handle(
            &client,
            &outbox,
            &shared,
            Command::Send {
                room: room.clone(),
                body: body.clone(),
                local: 2,
                reply: None,
                thread: Some(("$root".parse().unwrap(), "$latest".parse().unwrap())),
            },
        )
        .await
        .unwrap();
        handle(
            &client,
            &outbox,
            &shared,
            Command::Edit {
                room: room.clone(),
                event: "$edit".parse().unwrap(),
                body: body.clone(),
                previous_mentions: super::super::mentions::content(&body).mentions,
            },
        )
        .await
        .unwrap();
        handle(
            &client,
            &outbox,
            &shared,
            Command::Picture {
                room,
                name: "clip.mp4".into(),
                mime: "video/mp4".into(),
                bytes: include_bytes!("../../tests/media/clip.mp4").to_vec(),
                width: 64,
                height: 48,
                caption: body,
                duration: None,
                thumbnail: None,
                local: 3,
                reply: None,
                thread: None,
            },
        )
        .await
        .unwrap();
        let traffic = server.traffic.lock().unwrap();
        assert_eq!(traffic.sent.len(), 4);
        let reply_mentions = traffic.sent[0]["m.mentions"]["user_ids"]
            .as_array()
            .unwrap();
        assert!(reply_mentions.contains(&serde_json::json!("@member:example.org")));
        assert!(reply_mentions.contains(&serde_json::json!("@author:example.org")));
        assert_eq!(traffic.sent[1]["m.relates_to"]["rel_type"], "m.thread");
        assert_eq!(
            traffic.sent[1]["m.mentions"]["user_ids"],
            serde_json::json!(["@member:example.org"])
        );
        assert_eq!(
            traffic.sent[2]["m.new_content"]["m.mentions"]["user_ids"],
            serde_json::json!(["@member:example.org"])
        );
        assert!(
            traffic.sent[2]["m.mentions"]["user_ids"]
                .as_array()
                .is_none_or(|users| users.is_empty())
        );
        assert_eq!(
            traffic.sent[3]["m.mentions"]["user_ids"],
            serde_json::json!(["@member:example.org"])
        );
    })
    .await
    .expect("Mention sending test timed out");
}

#[tokio::test]
async fn file_downloads_report_progress_eta_and_clean_up_after_cancellation() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let (server, client, _) = room_admin_tests::setup(false).await;
        let bytes = (0..512 * 1024).map(|n| (n % 251) as u8).collect::<Vec<_>>();
        {
            let mut traffic = server.traffic.lock().unwrap();
            traffic.files.insert("installer".into(), bytes.clone());
            traffic.slow_downloads = true;
        }
        let source = MediaSource::Plain("mxc://example.org/installer".into());
        let destination = tempfile::tempdir().unwrap();
        let cancel = Arc::new(crate::downloads::Cancel::default());
        let mut progress = Vec::new();
        let path = crate::downloads::receive(&client, source.clone(), destination.path().into(), "setup.exe".into(), Some(bytes.len() as u64), cancel, |event| progress.push(event)).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(progress.iter().any(|event| matches!(event, crate::downloads::Progress::Receiving { received, total:Some(total), speed, eta:Some(_)} if *received > 0 && *total == bytes.len() as u64 && *speed > 0.)));
        assert_eq!(std::fs::read_dir(destination.path()).unwrap().count(), 1);
        let destination = tempfile::tempdir().unwrap();
        let cancel = Arc::new(crate::downloads::Cancel::default());
        let signal = cancel.clone();
        let result = crate::downloads::receive(&client, source, destination.path().into(), "setup.exe".into(), None, cancel, move |event| {
            if matches!(event, crate::downloads::Progress::Receiving { .. }) { signal.cancel(); }
        }).await;
        assert!(result.is_err());
        assert_eq!(std::fs::read_dir(destination.path()).unwrap().count(), 0);
    }).await.expect("File download integration test timed out");
}

#[tokio::test]
async fn encrypted_file_downloads_verify_hashes_before_publishing() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let (server, client, _) = room_admin_tests::setup(false).await;
        let content = b"A private attachment, not executable code";
        let mut reader = std::io::Cursor::new(content);
        let mut encryptor = matrix_sdk_crypto::AttachmentEncryptor::new(&mut reader);
        let mut ciphertext = Vec::new();
        encryptor.read_to_end(&mut ciphertext).unwrap();
        let info = encryptor.finish();
        let mut json = serde_json::to_value(info).unwrap();
        json["url"] = serde_json::json!("mxc://example.org/private-file");
        let source = MediaSource::Encrypted(Box::new(serde_json::from_value(json).unwrap()));
        server
            .traffic
            .lock()
            .unwrap()
            .files
            .insert("private-file".into(), ciphertext.clone());
        let destination = tempfile::tempdir().unwrap();
        let path = crate::downloads::receive(
            &client,
            source.clone(),
            destination.path().into(),
            "secret.zip".into(),
            None,
            Arc::default(),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(path).unwrap(), content);
        assert_eq!(std::fs::read_dir(destination.path()).unwrap().count(), 1);
        ciphertext[0] ^= 1;
        server
            .traffic
            .lock()
            .unwrap()
            .files
            .insert("private-file".into(), ciphertext);
        let destination = tempfile::tempdir().unwrap();
        assert!(
            crate::downloads::receive(
                &client,
                source,
                destination.path().into(),
                "secret.zip".into(),
                None,
                Arc::default(),
                |_| {}
            )
            .await
            .is_err()
        );
        assert_eq!(std::fs::read_dir(destination.path()).unwrap().count(), 0);
    })
    .await
    .expect("Encrypted download test timed out");
}

#[tokio::test]
async fn original_video_upload_survives_local_processing_failure_without_changing_bytes() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let (server, client, room) = room_admin_tests::setup(false).await;
        let bytes = include_bytes!("../../tests/media/clip.mp4")[..32].to_vec();
        let metadata = super::super::playback::prepare_upload(&bytes, "video/mp4").unwrap();
        let (outbox, mut updates) = ui::unbounded();
        handle(
            &client,
            &outbox,
            &Arc::new(Shared::default()),
            Command::Picture {
                room,
                name: "original.mp4".into(),
                mime: "video/mp4".into(),
                bytes: bytes.clone(),
                width: metadata.width,
                height: metadata.height,
                duration: metadata.duration,
                thumbnail: metadata.thumbnail,
                caption: "Keep my caption".into(),
                local: 1,
                reply: None,
                thread: None,
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            updates.next().await,
            Some(Update::Sent { event: Some(_), .. })
        ));
        let traffic = server.traffic.lock().unwrap();
        assert_eq!(traffic.uploads.len(), 1);
        assert_eq!(traffic.uploads[0], ("video/mp4".into(), bytes.clone()));
        assert_eq!(traffic.sent.len(), 1);
        let sent = &traffic.sent[0];
        assert_eq!(sent["msgtype"], "m.video");
        assert_eq!(sent["filename"], "original.mp4");
        assert_eq!(sent["body"], "Keep my caption");
        assert_eq!(sent["info"]["size"], bytes.len());
        assert!(sent["info"].get("w").is_none());
        assert!(sent["info"].get("h").is_none());
        assert!(sent["info"].get("thumbnail_url").is_none());
    })
    .await
    .unwrap();
}
