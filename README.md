# Pingulive Studio

App de escritorio en **Rust + Tauri v2** para grabar y emitir en directo a **Twitch**, **YouTube** y **X** simultáneamente (multistream real con `ffmpeg` + muxer `tee`). Incluye escenas con fuentes (pantalla, ventana, cámara, navegador, texto, color), vista previa con gizmos, transiciones, grabación local y streaming.

## Instalación

### Ubuntu/Debian (recomendado)

```bash
sudo install -d /etc/apt/keyrings
curl -fsSL https://raw.githubusercontent.com/Maalfer/pingulive/main/pingulive-archive-key.asc \
  | sudo gpg --dearmor -o /etc/apt/keyrings/pingulive.gpg
echo "deb [arch=amd64 signed-by=/etc/apt/keyrings/pingulive.gpg] https://maalfer.github.io/pingulive stable main" \
  | sudo tee /etc/apt/sources.list.d/pingulive.list
sudo apt update && sudo apt install pingulive-studio
```

Actualizar después: `sudo apt update && sudo apt upgrade pingulive-studio`

### Windows / macOS

Descarga el instalador desde los artifacts de los workflows **Windows CI** / **macOS CI** en la pestaña **Actions**.

### `.deb` manual

Artifact `pingulive-deb-ubuntu-24.04` del workflow **Linux CI**:

```bash
sudo apt install ./Pingulive\ Studio_*.deb
```

## Desarrollo

Requisitos: Rust estable, `ffmpeg` en el PATH y dependencias de Tauri (ver https://v2.tauri.app/start/prerequisites/).

```bash
cd src-tauri
cargo tauri dev      # desarrollo
cargo tauri build    # genera el bundle en target/release/bundle/
```

La configuración se guarda en `config.toml` (ver `config.example.toml`): resolución, FPS, bitrates de directo y grabación, carpeta de grabaciones, claves RTMP por plataforma y ajustes del agent API. La resolución inicial es `1920x1080`.

El frontend se divide entre `ui/app.js` (estado y controles comunes) y `ui/modules/` (configuración/audio, escenas/fuentes, vista previa, menús, eventos y distribución). Los scripts clásicos se cargan en orden desde `ui/index.html`.
