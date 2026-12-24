cask "krat" do
  version "0.2.0"
  sha256 "71f31a8f01bfafb705342264d12f52629a9c2fda1d982377a7fc917b013af285"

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
