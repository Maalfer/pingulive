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

### Linux (Flatpak)

Requisitos: `flatpak` y `flatpak-builder`.

```bash
# Instalar runtime/SDK de GNOME y extensión de Rust (solo la primera vez)
flatpak install flathub org.gnome.Platform//48 org.gnome.Sdk//48 \
  org.freedesktop.Sdk.Extension.rust-stable//24.08 \
  org.freedesktop.Platform.ffmpeg-full//24.08

# Construir e instalar
flatpak-builder --user --install --force-clean build-dir flatpak/com.pingulive.Studio.yml

# Ejecutar
flatpak run com.pingulive.Studio
```

> Nota: el manifest usa acceso a red durante la compilación para descargar dependencias de Cargo (`cargo fetch`). Para un build **offline**/Flathub puedes vendorizar las fuentes con `./flatpak/prepare-offline.sh` (usa `cargo vendor` → `flatpak/vendor`) y construir con `flatpak-builder --disable-network`.

### macOS (Homebrew)

```bash
brew install --cask https://raw.githubusercontent.com/Maalfer/pingulive/main/Casks/pingulive-studio.rb
```

Esto instala la app y `ffmpeg` como dependencia. Requiere macOS 12.3 o posterior (Apple Silicon o Intel).

Actualizar después:

```bash
brew upgrade --cask pingulive-studio
```

Los DMG llevan firma ad hoc, pero no están notarizados por Apple; macOS puede pedir que confirmes la apertura en **Ajustes del Sistema > Privacidad y seguridad**. macOS solicitará permisos de grabación de pantalla, micrófono y cámara cuando se usen esas fuentes; si se deniegan, actívalos ahí y vuelve a abrir la app. La captura de audio del sistema requiere un dispositivo virtual como BlackHole.

> Nota: la fórmula de Homebrew instala desde los assets del último release de GitHub. Para publicar un release nuevo, crea un tag `vX.Y.Z` (el workflow `Release macOS (Homebrew DMG)` compila los DMG y actualiza el cask con los checksums).

### Windows

Descarga el instalador desde los artifacts del workflow **Build Windows (.exe installer)** en la pestaña **Actions**.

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
