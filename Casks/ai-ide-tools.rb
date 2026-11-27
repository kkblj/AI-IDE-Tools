cask "ai-ide-tools" do
  version "1.5.2"
  sha256 "4bc1116b78817dc9c1bc06917a71dd2e3cde67a9a5b6be994ad022e336e9f9d7"

  url "https://github.com/ai-ide-tools/ai-ide-tools/releases/download/v#{version}/AI-IDE-Tools_#{version}_universal.dmg"
  name "AI IDE Tools"
  desc "Universal AI IDE account manager, multi-instance launcher & local API gateway (Antigravity, Codex, Cursor, Windsurf, Copilot & more)"
  homepage "https://github.com/ai-ide-tools/ai-ide-tools"

  auto_updates true

  app "AI-IDE-Tools.app"

  postflight_steps do
    run "/usr/bin/xattr",
        args: ["-cr", "{{appdir}}/AI-IDE-Tools.app"],
        sudo: true
  end

  zap trash: [
    "~/Library/Application Support/com.ai-ide-tools.app",
    "~/Library/Caches/com.ai-ide-tools.app",
    "~/Library/Preferences/com.ai-ide-tools.app.plist",
    "~/Library/Saved Application State/com.ai-ide-tools.app.savedState",
  ]

  caveats <<~EOS
    The app is automatically quarantined by macOS. A postflight hook has been added to remove this quarantine.
    If you still encounter the "App is damaged" error, please run:
      sudo xattr -rd com.apple.quarantine "/Applications/AI-IDE-Tools.app"
  EOS
end
