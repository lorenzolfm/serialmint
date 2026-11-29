const SUBSCRIPTIONS_PER_CONNECTION_MAX: usize = 32;

const WATCHERS_PER_CONNECTION_MAX: usize = 100;

const SUBSCRIPTION_ID_BYTES_MAX: usize = 128;

const NOTIFICATION_QUEUE_CAPACITY: usize = 256;

const MESSAGE_BYTES_MAX: usize = 64 * 1024;

const PING_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

const MISSED_PONGS_MAX: u8 = 2;

const JSONRPC_PARSE_ERROR: i32 = -32700;
const JSONRPC_INVALID_REQUEST: i32 = -32600;
const JSONRPC_METHOD_NOT_FOUND: i32 = -32601;
const JSONRPC_INVALID_PARAMS: i32 = -32602;
const JSONRPC_INTERNAL_ERROR: i32 = -32603;

pub(crate) fn routes(
    draining: stop::Draining,
) -> crate::rest::budgeted::BudgetedRouter<crate::state::AppState> {
    crate::rest::budgeted::BudgetedRouter::new(
        database::Budget::of(0),
        axum::Router::new().route(
            "/v1/ws",
            axum::routing::get(
                move |upgrade: axum::extract::ws::WebSocketUpgrade,
                      axum::extract::State(state): axum::extract::State<crate::state::AppState>| {
                    let draining = draining.clone();
                    async move { get_ws(upgrade, state, draining) }
                },
            ),
        ),
    )
}

fn get_ws(
    upgrade: axum::extract::ws::WebSocketUpgrade,
    state: crate::state::AppState,
    draining: stop::Draining,
) -> axum::response::Response {
    upgrade
        .max_message_size(MESSAGE_BYTES_MAX)
        .max_frame_size(MESSAGE_BYTES_MAX)
        .on_upgrade(move |socket| serve_socket(socket, state, draining))
}

#[derive(serde::Deserialize)]
struct SubscribeParams {
    kind: String,
    #[serde(rename = "subId")]
    subscription_id: String,
    filters: Vec<String>,
}

#[derive(serde::Deserialize)]
struct UnsubscribeParams {
    #[serde(rename = "subId")]
    subscription_id: String,
}

#[derive(serde::Serialize)]
struct WsOkResponse {
    jsonrpc: &'static str,
    result: WsOkResult,
    id: i64,
}

#[derive(serde::Serialize)]
struct WsOkResult {
    status: &'static str,
    #[serde(rename = "subId")]
    subscription_id: String,
}

#[derive(serde::Serialize)]
struct WsErrorResponse {
    jsonrpc: &'static str,
    error: WsErrorDetail,
    id: Option<i64>,
}

#[derive(serde::Serialize)]
struct WsErrorDetail {
    code: i32,
    message: &'static str,
}

#[derive(serde::Serialize)]
struct WsNotification {
    jsonrpc: &'static str,
    method: &'static str,
    params: WsNotificationParams,
}

#[derive(serde::Serialize)]
struct WsNotificationParams {
    #[serde(rename = "subId")]
    subscription_id: String,
    payload: serde_json::Value,
}

#[derive(serde::Serialize)]
struct ProofStatePayload {
    #[serde(rename = "Y")]
    hashed_secret: String,
    state: &'static str,
    witness: Option<String>,
}

enum WatcherEvent {
    Notification(String),
    Finished { subscription_id: String },
    CloseSocket,
}

struct SubscriptionEntry {
    handles: Vec<tokio::task::AbortHandle>,
    active_watchers: usize,
}

impl SubscriptionEntry {
    fn abort_all(&self) {
        for handle in &self.handles {
            handle.abort();
        }
    }
}

struct ActiveSubscriptions {
    entries: std::collections::HashMap<String, SubscriptionEntry>,
    watcher_count: usize,
}

impl ActiveSubscriptions {
    fn new() -> Self {
        Self { entries: std::collections::HashMap::new(), watcher_count: 0 }
    }

    fn insert(&mut self, subscription_id: String, handles: Vec<tokio::task::AbortHandle>) {
        let active_watchers = handles.len();
        self.watcher_count += active_watchers;
        assert!(
            self.entries
                .insert(subscription_id, SubscriptionEntry { handles, active_watchers })
                .is_none(),
            "duplicate subscription id passed to insert"
        );
    }

    fn remove(&mut self, subscription_id: &str) -> bool {
        if let Some(entry) = self.entries.remove(subscription_id) {
            self.watcher_count = self.watcher_count.saturating_sub(entry.active_watchers);
            entry.abort_all();
            true
        } else {
            false
        }
    }

    fn mark_watcher_finished(&mut self, subscription_id: &str) {
        if let Some(entry) = self.entries.get_mut(subscription_id)
            && entry.active_watchers > 0
        {
            entry.active_watchers -= 1;
            self.watcher_count = self.watcher_count.saturating_sub(1);
        }
    }
}

impl Drop for ActiveSubscriptions {
    fn drop(&mut self) {
        for entry in self.entries.values() {
            entry.abort_all();
        }
    }
}

fn serialize_ok(id: i64, subscription_id: String) -> String {
    serde_json::to_string(&WsOkResponse {
        jsonrpc: "2.0",
        result: WsOkResult { status: "OK", subscription_id },
        id,
    })
    .unwrap_or_else(|error| unreachable!("WsOkResponse serialization cannot fail: {error}"))
}

fn serialize_error(id: Option<i64>, code: i32, message: &'static str) -> String {
    serde_json::to_string(&WsErrorResponse {
        jsonrpc: "2.0",
        error: WsErrorDetail { code, message },
        id,
    })
    .unwrap_or_else(|error| unreachable!("WsErrorResponse serialization cannot fail: {error}"))
}

fn serialize_notification(subscription_id: &str, payload: serde_json::Value) -> String {
    serde_json::to_string(&WsNotification {
        jsonrpc: "2.0",
        method: "subscribe",
        params: WsNotificationParams { subscription_id: subscription_id.to_owned(), payload },
    })
    .unwrap_or_else(|error| unreachable!("WsNotification serialization cannot fail: {error}"))
}

fn proof_state_json(state: &features::swap::CheckedProofState) -> serde_json::Value {
    serde_json::to_value(ProofStatePayload {
        hashed_secret: state.hashed_secret.to_hex(),
        state: state.state.as_str(),
        witness: state.witness.clone(),
    })
    .unwrap_or_else(|error| unreachable!("ProofStatePayload serialization cannot fail: {error}"))
}

async fn send_text(socket: &mut axum::extract::ws::WebSocket, text: String) -> bool {
    socket.send(axum::extract::ws::Message::Text(text.into())).await.is_ok()
}

async fn send_watcher_end(
    sender: &tokio::sync::mpsc::Sender<WatcherEvent>,
    subscription_id: String,
    end: features::watch::End,
) {
    let event = match end {
        features::watch::End::Last | features::watch::End::Gone => {
            WatcherEvent::Finished { subscription_id }
        },
        features::watch::End::Idle | features::watch::End::Stopped => WatcherEvent::CloseSocket,
    };
    drop(sender.send(event).await);
}

async fn serve_socket(
    mut socket: axum::extract::ws::WebSocket,
    state: crate::state::AppState,
    draining: stop::Draining,
) {
    let (notify_sender, mut notify_receiver) =
        tokio::sync::mpsc::channel::<WatcherEvent>(NOTIFICATION_QUEUE_CAPACITY);
    let mut subscriptions = ActiveSubscriptions::new();
    let mut ping_interval = tokio::time::interval(PING_INTERVAL);
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let first_tick = ping_interval.tick().await;
    let mut idle_deadline = first_tick + features::watch::IDLE_MAX;
    let mut missed_pongs: u8 = 0;

    loop {
        let idle_sleep = tokio::time::sleep_until(idle_deadline);
        tokio::select! {
            biased;
            () = draining.begun() => {
                drop(socket.send(axum::extract::ws::Message::Close(None)).await);
                return;
            },
            () = idle_sleep => {
                drop(socket.send(axum::extract::ws::Message::Close(None)).await);
                return;
            },
            event = notify_receiver.recv() => {
                let Some(event) = event else {
                    return;
                };
                match event {
                    WatcherEvent::Notification(text) => {
                        idle_deadline = tokio::time::Instant::now() + features::watch::IDLE_MAX;
                        if !send_text(&mut socket, text).await {
                            return;
                        }
                    },
                    WatcherEvent::Finished { subscription_id } => {
                        subscriptions.mark_watcher_finished(&subscription_id);
                    },
                    WatcherEvent::CloseSocket => {
                        drop(socket.send(axum::extract::ws::Message::Close(None)).await);
                        return;
                    },
                }
            },
            _ = ping_interval.tick() => {
                if missed_pongs >= MISSED_PONGS_MAX {
                    drop(socket.send(axum::extract::ws::Message::Close(None)).await);
                    return;
                }
                missed_pongs += 1;
                let ping = axum::extract::ws::Message::Ping(axum::body::Bytes::new());
                if socket.send(ping).await.is_err() {
                    return;
                }
            },
            incoming = socket.recv() => {
                let Some(Ok(message)) = incoming else {
                    return;
                };
                match message {
                    axum::extract::ws::Message::Text(text) => {
                        idle_deadline = tokio::time::Instant::now() + features::watch::IDLE_MAX;
                        let replies = handle_text_message(
                            text.as_str(),
                            &state,
                            &mut subscriptions,
                            &notify_sender,
                        )
                        .await;
                        for reply in replies {
                            if !send_text(&mut socket, reply).await {
                                return;
                            }
                        }
                    },
                    axum::extract::ws::Message::Ping(payload) => {
                        if socket.send(axum::extract::ws::Message::Pong(payload)).await.is_err() {
                            return;
                        }
                    },
                    axum::extract::ws::Message::Pong(_) => {
                        missed_pongs = 0;
                    },
                    axum::extract::ws::Message::Close(_) => return,
                    axum::extract::ws::Message::Binary(_) => {
                        let reply = serialize_error(
                            None,
                            JSONRPC_INVALID_REQUEST,
                            "binary frames are not supported",
                        );
                        if !send_text(&mut socket, reply).await {
                            return;
                        }
                    },
                }
            },
        }
    }
}

async fn handle_text_message(
    raw: &str,
    state: &crate::state::AppState,
    subscriptions: &mut ActiveSubscriptions,
    notify_sender: &tokio::sync::mpsc::Sender<WatcherEvent>,
) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        return vec![serialize_error(None, JSONRPC_PARSE_ERROR, "invalid JSON")];
    };
    let Some(mut object) = value.as_object().cloned() else {
        return vec![serialize_error(None, JSONRPC_INVALID_REQUEST, "request must be an object")];
    };
    let id = object.get("id").and_then(serde_json::Value::as_i64);
    let Some(request_id) = id else {
        return vec![serialize_error(None, JSONRPC_INVALID_REQUEST, "id must be an integer")];
    };
    let jsonrpc = object.get("jsonrpc").and_then(serde_json::Value::as_str);
    if jsonrpc != Some("2.0") {
        return vec![serialize_error(
            Some(request_id),
            JSONRPC_INVALID_REQUEST,
            "jsonrpc must be 2.0",
        )];
    }
    let Some(method) = object.get("method").and_then(serde_json::Value::as_str).map(str::to_owned)
    else {
        return vec![serialize_error(
            Some(request_id),
            JSONRPC_INVALID_REQUEST,
            "method must be a string",
        )];
    };
    let params = object.remove("params").unwrap_or(serde_json::Value::Null);
    match method.as_str() {
        "subscribe" => {
            handle_subscribe(request_id, params, state, subscriptions, notify_sender).await
        },
        "unsubscribe" => handle_unsubscribe(request_id, params, subscriptions),
        _ => vec![serialize_error(Some(request_id), JSONRPC_METHOD_NOT_FOUND, "method not found")],
    }
}

fn handle_unsubscribe(
    id: i64,
    params: serde_json::Value,
    subscriptions: &mut ActiveSubscriptions,
) -> Vec<String> {
    let Ok(UnsubscribeParams { subscription_id }) = serde_json::from_value(params) else {
        return vec![serialize_error(
            Some(id),
            JSONRPC_INVALID_PARAMS,
            "invalid unsubscribe params",
        )];
    };
    if !subscriptions.remove(&subscription_id) {
        return vec![serialize_error(Some(id), JSONRPC_INVALID_PARAMS, "unknown subId")];
    }
    vec![serialize_ok(id, subscription_id)]
}

async fn handle_subscribe(
    id: i64,
    params: serde_json::Value,
    state: &crate::state::AppState,
    subscriptions: &mut ActiveSubscriptions,
    notify_sender: &tokio::sync::mpsc::Sender<WatcherEvent>,
) -> Vec<String> {
    let Ok(SubscribeParams { kind, subscription_id, filters }) = serde_json::from_value(params)
    else {
        return vec![serialize_error(Some(id), JSONRPC_INVALID_PARAMS, "invalid subscribe params")];
    };
    if subscription_id.is_empty()
        || subscription_id.len() > SUBSCRIPTION_ID_BYTES_MAX
        || subscriptions.entries.contains_key(&subscription_id)
    {
        return vec![serialize_error(
            Some(id),
            JSONRPC_INVALID_PARAMS,
            "invalid or duplicate subId",
        )];
    }
    let max_filters = usize::try_from(features::keysets::MAX_ARRAY_LENGTH)
        .unwrap_or_else(|_| unreachable!("MAX_ARRAY_LENGTH fits in usize"));
    if filters.is_empty() || filters.len() > max_filters {
        return vec![serialize_error(
            Some(id),
            JSONRPC_INVALID_PARAMS,
            "filters must contain 1 to 100 entries",
        )];
    }
    if subscriptions.entries.len() >= SUBSCRIPTIONS_PER_CONNECTION_MAX {
        return vec![serialize_error(
            Some(id),
            JSONRPC_INTERNAL_ERROR,
            "subscription limit exceeded for connection",
        )];
    }

    match kind.as_str() {
        "bolt11_mint_quote" => {
            subscribe_mint_quotes(
                id,
                subscription_id,
                &filters,
                state,
                subscriptions,
                notify_sender,
            )
            .await
        },
        "bolt11_melt_quote" => {
            subscribe_melt_quotes(
                id,
                subscription_id,
                &filters,
                state,
                subscriptions,
                notify_sender,
            )
            .await
        },
        "proof_state" => {
            subscribe_proof_states(
                id,
                subscription_id,
                &filters,
                state,
                subscriptions,
                notify_sender,
            )
            .await
        },
        _ => {
            vec![serialize_error(Some(id), JSONRPC_INVALID_PARAMS, "unsupported subscription kind")]
        },
    }
}

async fn subscribe_mint_quotes(
    id: i64,
    subscription_id: String,
    filters: &[String],
    state: &crate::state::AppState,
    subscriptions: &mut ActiveSubscriptions,
    notify_sender: &tokio::sync::mpsc::Sender<WatcherEvent>,
) -> Vec<String> {
    let mut quote_ids = Vec::with_capacity(filters.len());
    let mut seen = std::collections::HashSet::with_capacity(filters.len());
    for raw in filters {
        let Ok(quote_id) = features::mint::QuoteId::parse(raw) else {
            return vec![serialize_error(
                Some(id),
                JSONRPC_INVALID_PARAMS,
                "invalid mint quote id",
            )];
        };
        if seen.insert(quote_id.digest()) {
            quote_ids.push(quote_id);
        }
    }
    if subscriptions.watcher_count + quote_ids.len() > WATCHERS_PER_CONNECTION_MAX {
        return vec![serialize_error(
            Some(id),
            JSONRPC_INTERNAL_ERROR,
            "subscription limit exceeded for connection",
        )];
    }

    let mut opened_watchers = Vec::with_capacity(quote_ids.len());
    for quote_id in quote_ids {
        let opened = database::within(
            database::Budget::of(1),
            features::mint::watch(&state.database, &state.mint_quote_watch, quote_id.digest()),
        )
        .await;
        match opened {
            Ok(features::watch::Opened::Watching { first, watcher }) => {
                opened_watchers.push((quote_id, first, watcher));
            },
            Ok(features::watch::Opened::NotFound) => {
                return vec![serialize_error(
                    Some(id),
                    JSONRPC_INVALID_PARAMS,
                    "mint quote not found",
                )];
            },
            Ok(features::watch::Opened::Refused(_)) => {
                return vec![serialize_error(
                    Some(id),
                    JSONRPC_INTERNAL_ERROR,
                    "watch capacity unavailable",
                )];
            },
            Err(error) => {
                tracing::warn!(%error, "websocket mint quote subscribe failed");
                return vec![serialize_error(Some(id), JSONRPC_INTERNAL_ERROR, "internal error")];
            },
        }
    }

    let mut replies = Vec::with_capacity(1 + opened_watchers.len());
    replies.push(serialize_ok(id, subscription_id.clone()));
    let mut handles = Vec::with_capacity(opened_watchers.len());
    for (quote_id, first, mut watcher) in opened_watchers {
        let is_terminal = first.issued_at().is_some();
        if let Some(response) = crate::rest::mint::format_quote_response(quote_id, &first) {
            let payload = serde_json::to_value(response)
                .unwrap_or_else(|error| unreachable!("mint quote response serializes: {error}"));
            replies.push(serialize_notification(&subscription_id, payload));
        }
        if is_terminal {
            continue;
        }
        let sender = notify_sender.clone();
        let owned_subscription_id = subscription_id.clone();
        let handle = tokio::spawn(async move {
            loop {
                match watcher.next().await {
                    Ok(updated) => {
                        if let Some(response) =
                            crate::rest::mint::format_quote_response(quote_id, &updated)
                        {
                            let payload = serde_json::to_value(response).unwrap_or_else(|error| {
                                unreachable!("mint quote response serializes: {error}")
                            });
                            let notification = WatcherEvent::Notification(serialize_notification(
                                &owned_subscription_id,
                                payload,
                            ));
                            if sender.send(notification).await.is_err() {
                                break;
                            }
                        }
                    },
                    Err(end) => {
                        send_watcher_end(&sender, owned_subscription_id, end).await;
                        break;
                    },
                }
            }
        });
        handles.push(handle.abort_handle());
    }
    subscriptions.insert(subscription_id, handles);
    replies
}

async fn subscribe_melt_quotes(
    id: i64,
    subscription_id: String,
    filters: &[String],
    state: &crate::state::AppState,
    subscriptions: &mut ActiveSubscriptions,
    notify_sender: &tokio::sync::mpsc::Sender<WatcherEvent>,
) -> Vec<String> {
    let mut quote_ids = Vec::with_capacity(filters.len());
    let mut seen = std::collections::HashSet::with_capacity(filters.len());
    for raw in filters {
        let Ok(quote_id) = raw.parse::<features::melt::MeltQuoteId>() else {
            return vec![serialize_error(
                Some(id),
                JSONRPC_INVALID_PARAMS,
                "invalid melt quote id",
            )];
        };
        if seen.insert(quote_id.digest()) {
            quote_ids.push(quote_id);
        }
    }
    if subscriptions.watcher_count + quote_ids.len() > WATCHERS_PER_CONNECTION_MAX {
        return vec![serialize_error(
            Some(id),
            JSONRPC_INTERNAL_ERROR,
            "subscription limit exceeded for connection",
        )];
    }

    let mut opened_watchers = Vec::with_capacity(quote_ids.len());
    for quote_id in quote_ids {
        let opened = database::within(
            database::Budget::of(1),
            features::melt::watch(&state.database, &state.melt_quote_watch, quote_id.digest()),
        )
        .await;
        match opened {
            Ok(features::watch::Opened::Watching { first, watcher }) => {
                opened_watchers.push((quote_id, first, watcher));
            },
            Ok(features::watch::Opened::NotFound) => {
                return vec![serialize_error(
                    Some(id),
                    JSONRPC_INVALID_PARAMS,
                    "melt quote not found",
                )];
            },
            Ok(features::watch::Opened::Refused(_)) => {
                return vec![serialize_error(
                    Some(id),
                    JSONRPC_INTERNAL_ERROR,
                    "watch capacity unavailable",
                )];
            },
            Err(error) => {
                tracing::warn!(%error, "websocket melt quote subscribe failed");
                return vec![serialize_error(Some(id), JSONRPC_INTERNAL_ERROR, "internal error")];
            },
        }
    }

    let mut replies = Vec::with_capacity(1 + opened_watchers.len());
    replies.push(serialize_ok(id, subscription_id.clone()));
    let mut handles = Vec::with_capacity(opened_watchers.len());
    for (quote_id, first, mut watcher) in opened_watchers {
        let is_terminal = first.quote.paid_at().is_some();
        let response =
            crate::rest::melt::format_quote_response(quote_id, &first.quote, first.change);
        let payload = serde_json::to_value(response)
            .unwrap_or_else(|error| unreachable!("melt quote response serializes: {error}"));
        replies.push(serialize_notification(&subscription_id, payload));
        if is_terminal {
            continue;
        }
        let sender = notify_sender.clone();
        let owned_subscription_id = subscription_id.clone();
        let handle = tokio::spawn(async move {
            loop {
                match watcher.next().await {
                    Ok(updated) => {
                        let response = crate::rest::melt::format_quote_response(
                            quote_id,
                            &updated.quote,
                            updated.change,
                        );
                        let payload = serde_json::to_value(response).unwrap_or_else(|error| {
                            unreachable!("melt quote response serializes: {error}")
                        });
                        let notification = WatcherEvent::Notification(serialize_notification(
                            &owned_subscription_id,
                            payload,
                        ));
                        if sender.send(notification).await.is_err() {
                            break;
                        }
                    },
                    Err(end) => {
                        send_watcher_end(&sender, owned_subscription_id, end).await;
                        break;
                    },
                }
            }
        });
        handles.push(handle.abort_handle());
    }
    subscriptions.insert(subscription_id, handles);
    replies
}

async fn subscribe_proof_states(
    id: i64,
    subscription_id: String,
    filters: &[String],
    state: &crate::state::AppState,
    subscriptions: &mut ActiveSubscriptions,
    notify_sender: &tokio::sync::mpsc::Sender<WatcherEvent>,
) -> Vec<String> {
    let mut hashed_secrets = Vec::with_capacity(filters.len());
    let mut seen = std::collections::HashSet::with_capacity(filters.len());
    for raw in filters {
        let Ok(point) = cashu::Point::from_hex(raw) else {
            return vec![serialize_error(
                Some(id),
                JSONRPC_INVALID_PARAMS,
                "invalid proof Y point",
            )];
        };
        if seen.insert(point) {
            hashed_secrets.push(point);
        }
    }
    if subscriptions.watcher_count + hashed_secrets.len() > WATCHERS_PER_CONNECTION_MAX {
        return vec![serialize_error(
            Some(id),
            JSONRPC_INTERNAL_ERROR,
            "subscription limit exceeded for connection",
        )];
    }

    let mut opened_watchers = Vec::with_capacity(hashed_secrets.len());
    for hashed_secret in hashed_secrets {
        let opened = database::within(
            database::Budget::of(1),
            features::swap::watch_proof_state(
                &state.database,
                &state.proof_state_watch,
                hashed_secret,
            ),
        )
        .await;
        match opened {
            Ok(features::watch::Opened::Watching { first, watcher }) => {
                opened_watchers.push((first, watcher));
            },
            Ok(features::watch::Opened::NotFound | features::watch::Opened::Refused(_)) => {
                return vec![serialize_error(
                    Some(id),
                    JSONRPC_INTERNAL_ERROR,
                    "watch capacity unavailable",
                )];
            },
            Err(error) => {
                tracing::warn!(%error, "websocket proof state subscribe failed");
                return vec![serialize_error(Some(id), JSONRPC_INTERNAL_ERROR, "internal error")];
            },
        }
    }

    let mut replies = Vec::with_capacity(1 + opened_watchers.len());
    replies.push(serialize_ok(id, subscription_id.clone()));
    let mut handles = Vec::with_capacity(opened_watchers.len());
    for (first, mut watcher) in opened_watchers {
        let is_terminal = first.state == features::swap::TokenState::Spent;
        replies.push(serialize_notification(&subscription_id, proof_state_json(&first)));
        if is_terminal {
            continue;
        }
        let sender = notify_sender.clone();
        let owned_subscription_id = subscription_id.clone();
        let handle = tokio::spawn(async move {
            loop {
                match watcher.next().await {
                    Ok(updated) => {
                        let notification = WatcherEvent::Notification(serialize_notification(
                            &owned_subscription_id,
                            proof_state_json(&updated),
                        ));
                        if sender.send(notification).await.is_err() {
                            break;
                        }
                    },
                    Err(end) => {
                        send_watcher_end(&sender, owned_subscription_id, end).await;
                        break;
                    },
                }
            }
        });
        handles.push(handle.abort_handle());
    }
    subscriptions.insert(subscription_id, handles);
    replies
}
