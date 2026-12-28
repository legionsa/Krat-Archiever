cask "krat" do
  version "0.4.0"
  sha256 "f352bd060bfab02615459c6854aaf25d06a865cf42b12ee855c151da356fb057"

  url "https://github.com/legionsa/Krat-Archiever/releases/download/v#{version}/Krat_#{version}_universal.dmg",
      verified: "github.com/legionsa/Krat-Archiever/"
  name "Krat"
  desc "Memory-safe Rust successor to KGB Archiver (.zip, .7z, .rar, .kgb, .zpaq)"
  homepage "https://github.com/legionsa/Krat-Archiever"

  app "Krat.app"

  caveats <<~EOS
    Krat installs the Krat.app desktop bundle. The `krat` command-line tool is
    built separately from the source repository and is not bundled in the app.

    This local/cask artifact is ad-hoc signed unless a maintainer-notarized
    release asset is published. See docs/DISTRIBUTION.md for signing details.
  EOS
end
