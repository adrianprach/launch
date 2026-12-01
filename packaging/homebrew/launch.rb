# Homebrew Cask template for Launch.
#
# TODO: Before publishing to a Homebrew tap:
#   1. Replace `OWNER` with the GitHub organization or username hosting the repo.
#   2. Update `version` and set `sha256` from the release `SHA256SUMS.txt` file
#      (specifically the `Launch-<version>-universal.dmg` checksum).

cask "launch" do
  version "0.1.0"
  sha256 "REPLACE_WITH_DMG_SHA256_FROM_SHA256SUMS"

  url "https://github.com/OWNER/launch/releases/download/v#{version}/Launch-#{version}-universal.dmg"
  name "Launch"
  desc "Fast, local-first macOS launcher written in pure Rust and Rune"
  homepage "https://github.com/OWNER/launch"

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
