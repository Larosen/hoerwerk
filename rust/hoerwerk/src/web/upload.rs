//! Upload audiobooks from the browser into the inbox, e.g. ripped from CD.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use http_body_util::BodyExt;
use serde_json::json;

use super::{Reply, Req, error, json_reply};
use crate::app::App;
use crate::text::t;

type Params = HashMap<String, String>;

fn owner(req: &Req) -> String {
    format!("u{}", req.user_id())
}

pub async fn start(app: Arc<App>, req: Req, _: Params) -> Reply {
    match app.uploads.start(&owner(&req), &req.user_name()) {
        Ok(id) => json_reply(json!({"id": id})),
        Err(e) => error(400, e.0),
    }
}

/// One file; its path inside the upload (e.g. "Autor - Titel/CD1/01.mp3") in ?path=.
pub async fn put_file(app: Arc<App>, mut req: Req, p: Params) -> Reply {
    let Some(mut body) = req.raw.take() else {
        return error(411, t("Ungültige Länge", &[]));
    };
    let path = req.query.get("path").cloned().unwrap_or_default();
    let (length, who) = (req.length as u64, owner(&req));
    drop(req); // the request (not Sync) must not live across the await
    match app.uploads.put(&p["uid"], &path, &mut body, length, &who).await {
        Ok(v) => json_reply(v),
        Err(e) => {
            drain(body).await;
            error(400, e.0)
        }
    }
}

/// How much of a refused file is still read, and for how long.
const DRAIN_BYTES: usize = 64 << 20;
const DRAIN_TIME: Duration = Duration::from_secs(10);

/// An answer given while the file is still arriving gets lost: the connection is closed on the browser, which then
/// only says it was lost. So the rest is read and thrown away first – within limits.
async fn drain(mut body: Body) {
    let rest = async {
        let mut left = DRAIN_BYTES;
        while let Some(Ok(frame)) = body.frame().await {
            left = left.saturating_sub(frame.data_ref().map_or(0, |d| d.len()));
            if left == 0 {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(DRAIN_TIME, rest).await;
}

pub async fn finish(app: Arc<App>, req: Req, p: Params) -> Reply {
    let (a, uid, who) = (app.clone(), p["uid"].clone(), owner(&req));
    let names = match tokio::task::spawn_blocking(move || a.uploads.finish(&uid, &who))
        .await
        .expect("worker thread")
    {
        Ok(n) => n,
        Err(e) => return error(400, e.0),
    };
    if names.is_empty() {
        return error(400, t("Keine Dateien hochgeladen", &[]));
    }
    app.pipeline.arrived(&names);
    app.audit(&req.user_name(), &req.ip, "upload", &names.join(", "));
    json_reply(json!({"ok": true, "names": names}))
}

pub async fn cancel(app: Arc<App>, req: Req, p: Params) -> Reply {
    match app.uploads.cancel(&p["uid"], &owner(&req)) {
        Ok(()) => json_reply(json!({"ok": true})),
        Err(e) => error(400, e.0),
    }
}
