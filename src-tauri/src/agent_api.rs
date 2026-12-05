use crate::config::AppConfig;
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{header, HeaderMap, HeaderValue, Response, StatusCode},
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};
use tauri::{AppHandle, Emitter};
use tokio::{
    sync::{oneshot, Mutex},
    time::{timeout, Duration},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Clone, Default)]
pub struct AgentBridge {
    pending_invocations: Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>,
    pending_confirmations: Arc<Mutex<HashMap<String, oneshot::Sender<bool>>>>,
    next_id: Arc<AtomicU64>,
}

#[derive(Clone, Serialize)]
struct AgentInvocation {
    id: String,
    command: &'static str,
    arguments: Value,
}

#[derive(Clone, Serialize)]
struct AgentConfirmation {
    id: String,
    action: &'static str,
    description: &'static str,
}

impl AgentBridge {
    fn next_id(&self) -> String {
        format!("agent-{}", self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    pub async fn invoke(
        &self,
        app: &AppHandle,
        command: &'static str,
        arguments: Value,
    ) -> Result<Value, String> {
        let id = self.next_id();
        let (sender, receiver) = oneshot::channel();
        self.pending_invocations
            .lock()
            .await
            .insert(id.clone(), sender);

        if let Err(error) = app.emit(
            "pingulive-agent-invoke",
            AgentInvocation {
                id: id.clone(),
                command,
                arguments,
            },
        ) {
            self.pending_invocations.lock().await.remove(&id);
            return Err(format!("No se pudo enviar la acción a Pingulive: {error}"));
        }

        match timeout(REQUEST_TIMEOUT, receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("La acción del agente se canceló en Pingulive.".to_string()),
            Err(_) => {
                self.pending_invocations.lock().await.remove(&id);
                Err("Pingulive no respondió a la acción del agente a tiempo.".to_string())
            }
        }
    }

    pub async fn confirm(
        &self,
        app: &AppHandle,
        action: &'static str,
        description: &'static str,
    ) -> Result<(), String> {
        let id = self.next_id();
        let (sender, receiver) = oneshot::channel();
        self.pending_confirmations
            .lock()
            .await
            .insert(id.clone(), sender);

        if let Err(error) = app.emit(
            "pingulive-agent-confirmation",
            AgentConfirmation {
                id: id.clone(),
                action,
                description,
            },
        ) {
            self.pending_confirmations.lock().await.remove(&id);
            return Err(format!("No se pudo solicitar confirmación: {error}"));
        }

        match timeout(REQUEST_TIMEOUT, receiver).await {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err("Acción denegada por el usuario.".to_string()),
            Ok(Err(_)) => Err("La solicitud de confirmación se canceló.".to_string()),
            Err(_) => {
                self.pending_confirmations.lock().await.remove(&id);
                Err("La solicitud de confirmación expiró.".to_string())
            }
        }
    }

    pub async fn complete_invocation(
        &self,
        id: &str,
        result: Option<Value>,
        error: Option<String>,
    ) -> Result<(), String> {
        let sender = self
            .pending_invocations
            .lock()
            .await
            .remove(id)
            .ok_or_else(|| "La invocación ya expiró o no existe.".to_string())?;
        let result = match error {
            Some(error) => Err(error),
            None => Ok(result.unwrap_or(Value::Null)),
        };
        sender
            .send(result)
            .map_err(|_| "El cliente del agente ya no espera esta respuesta.".to_string())
    }

    pub async fn resolve_confirmation(&self, id: &str, approved: bool) -> Result<(), String> {
        let sender = self
            .pending_confirmations
            .lock()
            .await
            .remove(id)
            .ok_or_else(|| "La confirmación ya expiró o no existe.".to_string())?;
        sender
            .send(approved)
            .map_err(|_| "La solicitud del agente ya no está activa.".to_string())
    }
}

#[derive(Clone)]
pub struct AgentApiState {
    app: AppHandle,
    config: Arc<Mutex<AppConfig>>,
    bridge: AgentBridge,
}

impl AgentApiState {
    pub fn new(app: AppHandle, config: Arc<Mutex<AppConfig>>, bridge: AgentBridge) -> Self {
        Self {
            app,
            config,
            bridge,
        }
    }
}

pub fn router(state: AgentApiState) -> Router {
    Router::new()
        .route(
            "/mcp",
            get(method_not_allowed)
                .post(handle_mcp)
                .delete(method_not_allowed),
        )
        .layer(DefaultBodyLimit::max(64 * 1024))
        .with_state(state)
}

pub fn generate_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|error| format!("No se pudo generar el token MCP: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

async fn method_not_allowed() -> impl IntoResponse {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        "Usa POST para enviar solicitudes MCP.",
    )
}

async fn handle_mcp(
    State(state): State<AgentApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<axum::body::Body> {
    let (enabled, token) = {
        let config = state.config.lock().await;
        (config.agent_api_enabled, config.agent_api_token.clone())
    };
    if !enabled {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "La API MCP está desactivada.",
        )
            .into_response();
    }
    if token.is_empty() || !authorized(&headers, &token) {
        let mut response =
            (StatusCode::UNAUTHORIZED, "Token MCP no válido o ausente.").into_response();
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        return response;
    }

    let request: Value = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => {
            return rpc_error(
                Value::Null,
                -32700,
                "JSON inválido.",
                StatusCode::BAD_REQUEST,
            )
        }
    };
    if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return rpc_error(
            request.get("id").cloned().unwrap_or(Value::Null),
            -32600,
            "Solicitud JSON-RPC no válida.",
            StatusCode::BAD_REQUEST,
        );
    }
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return rpc_error(
            request.get("id").cloned().unwrap_or(Value::Null),
            -32600,
            "Falta el método JSON-RPC.",
            StatusCode::BAD_REQUEST,
        );
    };

    let Some(id) = request.get("id").filter(|id| !id.is_null()).cloned() else {
        if method.starts_with("notifications/") {
            return StatusCode::ACCEPTED.into_response();
        }
        return rpc_error(
            Value::Null,
            -32600,
            "Una solicitud JSON-RPC debe incluir id.",
            StatusCode::BAD_REQUEST,
        );
    };

    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    let result = match method {
        "initialize" => Ok(initialize_result(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => call_tool(&state, &params).await,
        _ => return rpc_error(id, -32601, "Método MCP no soportado.", StatusCode::OK),
    };

    match result {
        Ok(result) => rpc_result(id, result),
        Err(message) if method == "tools/call" => rpc_result(id, tool_error(&message)),
        Err(message) => rpc_error(id, -32602, &message, StatusCode::OK),
    }
}

fn authorized(headers: &HeaderMap, expected: &str) -> bool {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Some((scheme, provided)) = value.split_once(' ') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return false;
    }
    constant_time_eq(provided.as_bytes(), expected.as_bytes())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0u8, |diff, (a, b)| diff | (a ^ b))
        == 0
}

fn initialize_result(params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("2025-03-26");
    let protocol_version = match requested {
        "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25" => requested,
        _ => "2025-03-26",
    };
    json!({
        "protocolVersion": protocol_version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": {
            "name": "pingulive",
            "version": env!("CARGO_PKG_VERSION")
        }
    })
}

async fn call_tool(state: &AgentApiState, params: &Value) -> Result<Value, String> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| "tools/call requiere el nombre de la herramienta.".to_string())?;
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !arguments.is_object() {
        return Err("Los argumentos de la herramienta deben ser un objeto JSON.".to_string());
    }
    let tool = tool_specs()
        .into_iter()
        .find(|tool| tool.name == name)
        .ok_or_else(|| format!("Herramienta desconocida: {name}"))?;

    if let Some(description) = tool.confirmation {
        state
            .bridge
            .confirm(&state.app, tool.name, description)
            .await?;
    }
    let result = state
        .bridge
        .invoke(&state.app, tool.command, arguments)
        .await?;

    if tool.image_result {
        let data = result
            .as_str()
            .ok_or_else(|| "La vista previa no devolvió datos de imagen.".to_string())?;
        Ok(json!({
            "content": [{ "type": "image", "data": data, "mimeType": "image/jpeg" }],
            "isError": false
        }))
    } else {
        let text = serde_json::to_string_pretty(&result)
            .map_err(|error| format!("No se pudo serializar el resultado: {error}"))?;
        let mut response = json!({
            "content": [{ "type": "text", "text": text }],
            "isError": false
        });
        if result.is_object() {
            response["structuredContent"] = result;
        }
        Ok(response)
    }
}

fn rpc_result(id: Value, result: Value) -> Response<axum::body::Body> {
    (
        StatusCode::OK,
        Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })),
    )
        .into_response()
}

fn rpc_error(
    id: Value,
    code: i32,
    message: &str,
    status: StatusCode,
) -> Response<axum::body::Body> {
    (
        status,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        })),
    )
        .into_response()
}

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true
    })
}

struct ToolSpec {
    name: &'static str,
    command: &'static str,
    description: &'static str,
    input_schema: Value,
    confirmation: Option<&'static str>,
    image_result: bool,
    read_only: bool,
    destructive: bool,
}

fn tool(
    name: &'static str,
    command: &'static str,
    description: &'static str,
    input_schema: Value,
) -> ToolSpec {
    ToolSpec {
        name,
        command,
        description,
        input_schema,
        confirmation: None,
        image_result: false,
        read_only: false,
        destructive: false,
    }
}

fn read_tool(
    name: &'static str,
    command: &'static str,
    description: &'static str,
    input_schema: Value,
) -> ToolSpec {
    ToolSpec {
        read_only: true,
        ..tool(name, command, description, input_schema)
    }
}

fn confirmed_tool(
    name: &'static str,
    command: &'static str,
    description: &'static str,
    input_schema: Value,
    confirmation: &'static str,
) -> ToolSpec {
    ToolSpec {
        confirmation: Some(confirmation),
        ..tool(name, command, description, input_schema)
    }
}

fn destructive_tool(
    name: &'static str,
    command: &'static str,
    description: &'static str,
    input_schema: Value,
    confirmation: &'static str,
) -> ToolSpec {
    ToolSpec {
        destructive: true,
        ..confirmed_tool(name, command, description, input_schema, confirmation)
    }
}

fn no_args_schema() -> Value {
    json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

fn object_schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

fn payload_schema(properties: Value, required: &[&str]) -> Value {
    object_schema(
        json!({ "payload": object_schema(properties, required) }),
        &["payload"],
    )
}

fn string_field(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn number_field(description: &str) -> Value {
    json!({ "type": "number", "description": description })
}

fn transform_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "x": number_field("Posición horizontal normalizada."),
            "y": number_field("Posición vertical normalizada."),
            "width": number_field("Ancho normalizado."),
            "height": number_field("Alto normalizado."),
            "opacity": number_field("Opacidad entre 0 y 1."),
            "fit_mode": { "type": "string", "enum": ["contain", "cover", "stretch"] }
        },
        "additionalProperties": true
    })
}

fn tool_specs() -> Vec<ToolSpec> {
    let empty = no_args_schema();
    let id_fields = json!({
        "scene_id": string_field("Identificador de la escena."),
        "source_id": string_field("Identificador de la fuente.")
    });
    let id_required = &["scene_id", "source_id"][..];
    let mut tools = vec![
        read_tool("pingulive_get_status", "get_status", "Consultar estado del directo y la grabación.", empty.clone()),
        confirmed_tool("pingulive_start_stream", "start_stream", "Iniciar el directo hacia las plataformas configuradas.", empty.clone(), "El agente quiere iniciar un directo. El contenido se emitirá públicamente."),
        confirmed_tool("pingulive_stop_stream", "stop_stream", "Detener el directo activo.", empty.clone(), "El agente quiere detener el directo activo."),
        tool("pingulive_start_recording", "start_recording", "Iniciar una grabación local.", empty.clone()),
        confirmed_tool("pingulive_stop_recording", "stop_recording", "Finalizar la grabación local activa.", empty.clone(), "El agente quiere detener la grabación local activa."),
        read_tool("pingulive_get_recording_status", "get_recording_status", "Consultar el estado de grabación.", empty.clone()),
        tool("pingulive_open_recordings_folder", "open_recordings_folder", "Abrir la carpeta de grabaciones.", empty.clone()),
        tool("pingulive_choose_recordings_folder", "choose_recordings_folder", "Abrir el selector del sistema para elegir la carpeta de grabaciones.", empty.clone()),
        read_tool("pingulive_get_config", "get_config", "Consultar la configuración pública; las claves se devuelven enmascaradas.", empty.clone()),
        tool(
            "pingulive_update_config",
            "update_config",
            "Actualizar configuración de entrada, codificación, audio, transición, plataformas o carpeta. Envía solo los campos que cambian; las claves enmascaradas se conservan.",
            object_schema(json!({ "payload": { "type": "object", "additionalProperties": true } }), &["payload"]),
        ),
        tool("pingulive_update_audio", "update_audio", "Actualizar la configuración de audio.", object_schema(json!({ "audio": { "type": "object", "additionalProperties": true } }), &["audio"])),
        read_tool("pingulive_get_audio_levels", "get_audio_levels", "Consultar los niveles de audio actuales.", empty.clone()),
        tool("pingulive_toggle_platform", "toggle_platform", "Habilitar o deshabilitar Twitch, YouTube o X.", object_schema(json!({ "name": { "type": "string", "enum": ["twitch", "youtube", "twitter"] } }), &["name"])),
        read_tool("pingulive_list_scenes", "get_scenes", "Listar escenas y fuentes, incluida la escena activa.", empty.clone()),
        tool("pingulive_add_scene", "add_scene", "Crear una escena.", payload_schema(json!({ "name": string_field("Nombre de la nueva escena.") }), &["name"])),
        tool("pingulive_rename_scene", "rename_scene", "Cambiar el nombre de una escena.", payload_schema(json!({ "scene_id": string_field("Identificador de la escena."), "name": string_field("Nuevo nombre.") }), &["scene_id", "name"])),
        destructive_tool("pingulive_remove_scene", "remove_scene", "Eliminar una escena.", payload_schema(json!({ "scene_id": string_field("Identificador de la escena.") }), &["scene_id"]), "El agente quiere eliminar una escena. Esta acción no se puede deshacer."),
        tool("pingulive_set_active_scene", "set_active_scene", "Activar una escena.", payload_schema(json!({ "scene_id": string_field("Identificador de la escena.") }), &["scene_id"])),
        tool("pingulive_add_source", "add_source", "Añadir una fuente a una escena. Tipos habituales: screen_capture, window_capture, camera, image, media, text, color y browser.", payload_schema(json!({
            "scene_id": string_field("Escena de destino."),
            "name": string_field("Nombre de la fuente."),
            "kind": string_field("Tipo de fuente."),
            "transform": transform_schema(),
            "settings": { "type": "object", "additionalProperties": true }
        }), &["scene_id", "name", "kind"])),
        tool("pingulive_update_source", "update_source", "Actualizar nombre, transformación o ajustes de una fuente.", payload_schema(json!({
            "scene_id": string_field("Escena que contiene la fuente."),
            "source_id": string_field("Identificador de la fuente."),
            "name": string_field("Nuevo nombre, si se cambia."),
            "transform": transform_schema(),
            "settings": { "type": "object", "additionalProperties": true }
        }), &["scene_id", "source_id"])),
        tool("pingulive_preview_source_transform", "preview_source_transform", "Actualizar temporalmente la transformación de una fuente durante una edición; usa update_source para guardarla.", payload_schema(json!({
            "scene_id": string_field("Escena que contiene la fuente."),
            "source_id": string_field("Identificador de la fuente."),
            "transform": transform_schema()
        }), &["scene_id", "source_id", "transform"])),
        tool("pingulive_move_source", "move_source", "Cambiar el orden de una fuente en la escena.", payload_schema(json!({
            "scene_id": string_field("Escena que contiene la fuente."),
            "source_id": string_field("Identificador de la fuente."),
            "delta": { "type": "integer", "description": "Posiciones que se mueve; positivo sube en la lista." }
        }), &["scene_id", "source_id", "delta"])),
        destructive_tool("pingulive_remove_source", "remove_source", "Eliminar una fuente.", payload_schema(id_fields.clone(), id_required), "El agente quiere eliminar una fuente. Esta acción no se puede deshacer."),
        tool("pingulive_toggle_source", "toggle_source", "Activar o desactivar una fuente.", payload_schema(id_fields.clone(), id_required)),
        tool("pingulive_set_active_source", "set_active_source", "Seleccionar la fuente activa en la interfaz.", payload_schema(id_fields.clone(), id_required)),
        read_tool("pingulive_list_capture_targets", "list_capture_targets", "Listar monitores disponibles para captura.", empty.clone()),
        read_tool("pingulive_list_cameras", "list_cameras", "Listar cámaras disponibles.", empty.clone()),
        read_tool("pingulive_list_audio_devices", "list_audio_devices", "Listar dispositivos de audio disponibles.", empty.clone()),
        read_tool("pingulive_get_window_picker", "get_window_picker", "Consultar el selector disponible para capturas de ventana.", empty.clone()),
        read_tool("pingulive_get_gpu_capability", "get_gpu_capability", "Consultar los codificadores y capacidades de GPU.", empty.clone()),
        tool("pingulive_set_capture_target", "set_capture_target", "Asignar un monitor a una fuente de captura de pantalla.", payload_schema(json!({
            "target_id": string_field("Identificador del monitor."),
            "scene_id": string_field("Escena de la fuente."),
            "source_id": string_field("Fuente de captura.")
        }), &["target_id", "scene_id", "source_id"])),
        tool("pingulive_select_window_capture", "select_window_capture", "Iniciar el selector del sistema para elegir una ventana.", payload_schema(id_fields.clone(), id_required)),
        tool("pingulive_select_portal_screen_capture", "select_portal_screen_capture", "Solicitar al sistema una sesión de captura de pantalla.", payload_schema(id_fields, id_required)),
        read_tool("pingulive_get_preview_port", "get_preview_port", "Consultar el puerto local de la vista previa.", empty.clone()),
        read_tool("pingulive_get_preview_frame", "get_preview_frame", "Obtener el fotograma JPEG actual de la vista previa.", empty.clone()),
        read_tool("pingulive_get_system_stats", "get_system_stats", "Consultar el uso actual de CPU.", empty),
    ];

    if let Some(preview) = tools
        .iter_mut()
        .find(|tool| tool.name == "pingulive_get_preview_frame")
    {
        preview.image_result = true;
    }
    tools
}

fn tool_definitions() -> Vec<Value> {
    tool_specs()
        .into_iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": tool.input_schema,
                "annotations": {
                    "readOnlyHint": tool.read_only,
                    "destructiveHint": tool.destructive,
                    "openWorldHint": matches!(
                        tool.command,
                        "start_stream" | "stop_stream"
                    )
                }
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn generated_token_is_256_bits_encoded_as_hex() {
        let token = generate_token().unwrap();
        assert_eq!(token.len(), 64);
        assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn authorization_requires_matching_bearer_token() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer secret"),
        );
        assert!(authorized(&headers, "secret"));
        assert!(!authorized(&headers, "other"));
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Basic secret"),
        );
        assert!(!authorized(&headers, "secret"));
    }

    #[test]
    fn tool_names_are_unique_and_cover_streaming_scene_and_source_controls() {
        let specs = tool_specs();
        let names = specs.iter().map(|tool| tool.name).collect::<HashSet<_>>();
        assert_eq!(names.len(), specs.len());
        for expected in [
            "pingulive_get_status",
            "pingulive_start_stream",
            "pingulive_list_scenes",
            "pingulive_update_source",
            "pingulive_get_preview_frame",
        ] {
            assert!(names.contains(expected), "missing tool {expected}");
        }
        for expected in [
            "pingulive_start_stream",
            "pingulive_stop_stream",
            "pingulive_stop_recording",
            "pingulive_remove_scene",
            "pingulive_remove_source",
        ] {
            assert!(
                specs
                    .iter()
                    .find(|tool| tool.name == expected)
                    .is_some_and(|tool| tool.confirmation.is_some()),
                "{expected} must ask for user confirmation"
            );
        }
    }
}
