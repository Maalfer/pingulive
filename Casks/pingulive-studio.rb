cask "pingulive-studio" do
  arch arm: "aarch64", intel: "x64"

  version "0.1.0"
  sha256 :no_check

  url "https://github.com/Maalfer/pingulive/releases/download/v#{version}/Pingulive-Studio_#{version}_#{arch}.dmg",
      verified: "github.com/Maalfer/pingulive/"
  name "Pingulive Studio"
  desc "Desktop multistreaming studio for Twitch, YouTube and X"
  homepage "https://github.com/Maalfer/pingulive"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on macos: ">= :monterey"
  depends_on formula: "ffmpeg"

  app "Pingulive Studio.app"

  zap trash: [
    "~/Library/Application Support/com.pingulive.studio",
    "~/Library/Caches/com.pingulive.studio",
    "~/Library/Preferences/com.pingulive.studio.plist",
    "~/Library/Saved Application State/com.pingulive.studio.savedState",
  ]

  caveats <<~EOS
    Pingulive requiere FFmpeg para emitir, grabar y capturar dispositivos.
    Se instala automáticamente como dependencia de Homebrew.

    Si macOS bloquea la apertura por no estar notarizada, ve a
    Ajustes del Sistema > Privacidad y seguridad y confirma la apertura.

    La captura de audio del sistema en macOS requiere un dispositivo
    virtual como BlackHole.
  EOS
end
