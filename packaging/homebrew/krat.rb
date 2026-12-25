cask "krat" do
  version "0.3.0"
  sha256 "d777163da5f7b931fe92f42e8f5401512f1274a8926a59dc28288719ae36e072"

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
