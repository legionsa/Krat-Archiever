cask "krat" do
  version "0.1.0"
  sha256 "6c7a6083057d87425da43e49811c7ac3591e3c66ed1d9f532f90c5bd6e991a8f"

  url "https://github.com/krat-archiver/krat/releases/download/v#{version}/Krat_#{version}_universal.dmg",
      verified: "github.com/krat-archiver/krat/"
  name "Krat"
  desc "Memory-safe Rust successor to KGB Archiver (.zip, .7z, .rar, .kgb, .zpaq)"
  homepage "https://github.com/krat-archiver/krat"

  app "Krat.app"

  caveats <<~EOS
    Krat installs the Krat.app bundle. The `krat` CLI is not symlinked into
    your PATH by the cask. To use the CLI, add the app bundle to PATH or run:

      /Applications/Krat.app/Contents/MacOS/krat

    (or create your own symlink, e.g. sudo ln -s .../krat /usr/local/bin/krat).

    Notarization and automatic updates require maintainer signing credentials
    and are not performed by this cask. See docs/DISTRIBUTION.md.
  EOS
end
