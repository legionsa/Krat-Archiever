cask "krat" do
  version "0.2.1"
  sha256 "1d705b011af647fd7d345ce4687764b824267c15d169f62a02c9b5a5dc3fcccb"

  url "https://github.com/krat-archiver/krat/releases/download/v#{version}/Krat_#{version}_universal.dmg",
      verified: "github.com/krat-archiver/krat/"
  name "Krat"
  desc "Memory-safe Rust successor to KGB Archiver (.zip, .7z, .rar, .kgb, .zpaq)"
  homepage "https://github.com/krat-archiver/krat"

  app "Krat.app"

  caveats <<~EOS
    Krat installs the Krat.app desktop bundle. The `krat` command-line tool is
    built separately from the source repository and is not bundled in the app.

    This local/cask artifact is ad-hoc signed unless a maintainer-notarized
    release asset is published. See docs/DISTRIBUTION.md for signing details.
  EOS
end
