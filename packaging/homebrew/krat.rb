cask "krat" do
  version "0.4.2"
  sha256 "5d40c3db7d5b588c1905dbcbd506cafd773de2670e4b98199abe1a3059e8a33b"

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
