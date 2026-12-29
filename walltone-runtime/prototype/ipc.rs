use serde::{Deserialize, Serialize};

use crate::scene::SceneDefinition;

#[derive(Debug, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum RequestPayload {
    Ping,
    Kill,
    SetScene { scene: SceneDefinition },
    RenderPreview {
        scene: SceneDefinition,
        output_path: String,
        width: u32,
        height: u32,
        output_id: Option<String>,
    },
}

#[derive(Debug, Deserialize)]
pub struct RequestMessage {
    pub id: String,
    #[serde(flatten)]
    pub payload: RequestPayload,
}

#[derive(Debug, Serialize)]
pub struct ResponseMessage {
    pub id: String,
    pub ok: bool,
    pub error: Option<String>,
}
