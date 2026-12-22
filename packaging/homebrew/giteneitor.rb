# Template of the cask for the tap MaquinaTech/homebrew-tap (Casks/giteneitor.rb).
# scripts/package-managers.sh fills it in from a published release.
cask "giteneitor" do
  version "@VERSION@"
  sha256 "@SHA256@"

  url "https://github.com/MaquinaTech/giteneitor/releases/download/v#{version}/Giteneitor-#{version}-macos.dmg"
  name "Giteneitor"
  desc "Featherweight Git client built for the age of coding agents"
  homepage "https://giteneitor.vercel.app"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on macos: ">= :sequoia"

  app "Giteneitor.app"

  zap trash: [
    "~/Library/Application Support/Giteneitor",
    "~/Library/Caches/Giteneitor",
  ]
end
