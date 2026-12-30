const repository = "https://github.com/Jordessey/iRacing-Shot-Planner";
const latestRelease = "https://api.github.com/repos/Jordessey/iRacing-Shot-Planner/releases/latest";
const stableTag = /^v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)$/;

async function showDownload() {
  const status = document.querySelector("#release-status");
  const releasePage = document.querySelector("#release-page");
  const installer = document.querySelector("#installer");
  const checksum = document.querySelector("#checksum");

  try {
    const response = await fetch(latestRelease, { signal: AbortSignal.timeout(8000) });
    if (response.status === 404) {
      status.textContent = "The first stable Windows release hasn’t been published yet.";
      return;
    }
    if (!response.ok) throw new Error("Release lookup failed");

    const release = await response.json();
    const tag = release.tag_name;
    if (release.draft !== false || release.prerelease !== false || !stableTag.test(tag)) {
      throw new Error("Unexpected GitHub release");
    }
    const filename = `iracing-shot-planner-${tag.slice(1)}-windows-x64-setup.exe`;
    const uploaded = name => release.assets.some(asset => asset.state === "uploaded" && asset.name === name);
    releasePage.href = `${repository}/releases/tag/${tag}`;
    releasePage.textContent = `Release notes for ${tag}`;
    if (!uploaded(filename)) {
      status.textContent = `Release ${tag} has no Windows installer attached.`;
      return;
    }

    const url = `${repository}/releases/download/${tag}/${filename}`;
    status.textContent = `Latest release ${tag}`;
    installer.href = url;
    installer.hidden = false;
    if (uploaded(`${filename}.sha256`)) {
      checksum.href = `${url}.sha256`;
      checksum.hidden = false;
    }
  } catch {
    status.textContent = "The download lookup is unavailable. Check GitHub Releases for Windows installers.";
  }
}

showDownload();
