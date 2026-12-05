# Pingulive Studio

**Pingulive Studio** es una app de escritorio en **Rust + Tauri v2** (estilo OBS, enfocada en multistreaming) para emitir en vivo a **Twitch**, **YouTube** y **X (Twitter)** al mismo tiempo.

Usa un motor de streaming basado en `ffmpeg`: **una sola codificación** se reparte a múltiples destinos RTMP (muxer `tee`).

## Qué incluye

- **App de escritorio** (Tauri) — no es una interfaz web en navegador.
- **Multistream real** a Twitch, YouTube y X (Twitter) simultáneamente.
- Control de directo: iniciar/detener, estado, logs.
- Captura continua de pantalla en COSMIC/Wayland mediante ScreenCast/PipeWire al aplicar un monitor; la selección del portal se recuerda por fuente.
- Grabación local de la entrada configurada en MP4, guardada en `Vídeos/Pingulive`, con codificador CPU o GPU compatible.
- Ajuste de FPS para vista previa y captura (1–60 FPS; la captura COSMIC de respaldo puede limitarse a 30 FPS).
- Configuración por plataforma (URL RTMP + stream key), con claves enmascaradas en la UI.
- Entradas:
  - `test` (barras de color + tono, para pruebas)
  - `rtmp` (tomar señal RTMP desde OBS/MediaMTX/etc.)
  - `file` (reproducir video en bucle)

## Estructura

```
ui/                 # Interfaz de la app (frontend estático)
src-tauri/
  src/
    main.rs         # Entry point Tauri
    lib.rs          # Comandos Tauri + estado de la app
    config.rs       # Configuración TOML
    stream.rs       # Motor multistream (ffmpeg)
  tauri.conf.json   # Configuración de la app de escritorio
  Cargo.toml
config.example.toml
```

## Requisitos

- **Rust** estable (https://rustup.rs)
- **Dependencias de Tauri en Linux** (WebKitGTK, etc.). Ver: https://v2.tauri.app/start/prerequisites/
- **PipeWire y libclang** para compilar la captura de ventanas mediante el portal ScreenCast.
- **ffmpeg** en el PATH

Ejemplo (Ubuntu/Debian) para dependencias de Tauri:

```bash
sudo apt update
sudo apt install -y libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev libpipewire-0.3-dev libspa-0.2-dev libclang-dev ffmpeg
```

## Ejecutar en desarrollo

```bash
# Opción A: con Tauri CLI
cargo install tauri-cli --version '^2'
cd src-tauri
cargo tauri dev

# Opción B: ejecutar el binario de la app (desde src-tauri)
cd src-tauri
cargo run
```

## Build de app de escritorio

```bash
cd src-tauri
cargo tauri build
```

El bundle se genera en `src-tauri/target/release/bundle/`.

### Integración continua en GitHub Actions

El workflow `.github/workflows/linux.yml` ejecuta las pruebas Rust y las pruebas de grabación CPU/escenas con FFmpeg en Ubuntu 24.04; después genera el paquete `.deb`. Se ejecuta en cada `push`, pull request o manualmente desde la pestaña **Actions**. El paquete se descarga como artefacto `pingulive-deb-ubuntu-24.04` de la ejecución.

### Instalación en Ubuntu/Debian (repositorio APT)

Pingulive Studio se distribuye mediante un **repositorio APT propio** (GitHub Pages), firmado con GPG y actualizado automáticamente cada vez que se publica un nuevo build de Linux. Una vez añadido, `apt upgrade` mantiene la app siempre actualizada.

**1. Descargar e importar la clave pública del repositorio:**

```bash
sudo install -d /etc/apt/keyrings
curl -fsSL https://raw.githubusercontent.com/Maalfer/pingulive/main/pingulive-archive-key.asc \
  | sudo gpg --dearmor -o /etc/apt/keyrings/pingulive.gpg
```

**2. Añadir la fuente del repositorio:**

```bash
echo "deb [arch=amd64 signed-by=/etc/apt/keyrings/pingulive.gpg] https://maalfer.github.io/pingulive stable main" \
  | sudo tee /etc/apt/sources.list.d/pingulive.list
```

**3. Instalar la app:**

```bash
sudo apt update
sudo apt install pingulive-studio
```

A partir de ahí, para actualizar solo hay que ejecutar:

```bash
sudo apt update && sudo apt upgrade pingulive-studio
```

> **Nota:** el repositorio APT está disponible solo para **amd64** (paquetes compilados en Ubuntu 24.04). Para Windows y macOS, descarga el instalador desde los artifacts de los workflows **Windows CI** y **macOS CI** en la pestaña **Actions**.

### Instalación manual del `.deb`

Si prefieres no usar el repositorio, descarga el artefacto `pingulive-deb-ubuntu-24.04` del workflow **Linux CI** y ejecuta:

```bash
sudo apt install ./Pingulive\ Studio_*.deb
# o
sudo dpkg -i Pingulive\ Studio_*.deb && sudo apt -f install
```

## Configuración

La app lee/guarda `config.toml` (en el directorio de trabajo al ejecutar la app). También puedes copiar el ejemplo:

```bash
cp config.example.toml config.toml
```

El bitrate de los directos y el de las grabaciones locales se configuran por separado. Las grabaciones usan `12000k` por defecto para mejorar el detalle a 1080p; un bitrate mayor aumenta el tamaño de los archivos.

### Conectar agentes de IA (MCP)

En **Ajustes → Agentes IA** puedes activar el endpoint **MCP Streamable HTTP** para conectar agentes locales, sin depender de un proveedor o modelo concreto. La API está desactivada por defecto y solo escucha en `127.0.0.1`. La pantalla muestra el endpoint y permite copiar el encabezado `Authorization: Bearer <token>` necesario para el cliente MCP.

El servidor ofrece herramientas para consultar estado, escenas, fuentes, dispositivos y vista previa, además de gestionar configuración, grabación, captura y directos. Iniciar/detener un directo y eliminar escenas o fuentes requieren confirmación en Pingulive. El token se guarda junto a la configuración con permisos privados en sistemas Unix; renuévalo desde Ajustes para invalidar el anterior.

### Plataformas

- **Twitch**: `rtmp_url` = `rtmp://live.twitch.tv/app` (o ingesta cercana) + tu stream key.
- **YouTube**: `rtmp_url` = `rtmp://a.rtmp.youtube.com/live2` + tu stream key.
- **X (Twitter)**: usa la URL/clave RTMP(S) que te entrega X Media Studio / Producer (varía por cuenta/región).

## Notas

- Las stream keys se guardan localmente en `config.toml` y se muestran enmascaradas en la UI.
- El multistream usa un solo proceso `ffmpeg` con salidas `tee`.
- La tasa real de captura en COSMIC depende del tiempo que tarde el portal en devolver cada captura; configurar más FPS no garantiza que el sistema los alcance.
- La primera selección de una fuente de ventana abre el portal ScreenCast de COSMIC; debe seleccionarse de nuevo tras reiniciar la aplicación.
- El modo GPU comprueba un codificador VAAPI o NVENC funcional antes de grabar y devuelve un error si no hay uno disponible.
- MVP enfocado en multistream: todavía no incluye compositor nativo de escenas/overlays ni captura directa de cámara o micrófono.

## Próximos pasos (hacia “OBS completo”)

- Captura nativa de cámara y micrófono.
- Preview en tiempo real dentro de la app.
- Escenas, fuentes, overlays y transiciones.
- Mezclador de audio.
- Chat unificado (Twitch/YouTube/X).
