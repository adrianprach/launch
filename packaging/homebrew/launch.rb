# Homebrew Cask template for Launch.
#
# Before publishing to a tap, bump `version` and set `sha256` to the
# `Launch-<version>-universal.dmg` line from the release SHA256SUMS.txt.

cask "launch" do
  version "0.5.12"
  sha256 "REPLACE_WITH_DMG_SHA256_FROM_SHA256SUMS"

  url "https://github.com/adrianprach/launch/releases/download/v#{version}/Launch-#{version}-universal.dmg"
  name "Launch"
  desc "Fast, local-first macOS launcher written in pure Rust and Rune"
  homepage "https://github.com/adrianprach/launch"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on macos: ">= :monterey"

  app "Launch.app"

  zap trash: [
    "~/Library/Application Support/Launch",
    "~/Library/Logs/Launch",
  ]
end
