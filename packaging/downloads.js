const platform = navigator.userAgentData?.platform || navigator.platform || navigator.userAgent;
const mobile = navigator.userAgentData?.mobile
  || /Android|iPhone|iPad|iPod|CrOS/i.test(navigator.userAgent)
  || (/mac/i.test(platform) && navigator.maxTouchPoints > 1);
const os = /win/i.test(platform) ? "windows" : /mac/i.test(platform) ? "macos" : /linux/i.test(platform) ? "linux" : null;

const recommended = document.querySelector("#recommended-installer");
if (mobile) {
  recommended.append(document.querySelector("#browser-option").content.cloneNode(true));
  document.querySelector("#all-installers").open = false;
} else if (os) {
  recommended.append(document.querySelector(`#${os}-installer`));
  document.querySelector("#all-installers").open = false;
}

const copy = document.querySelector("#copy-command");
if (navigator.clipboard) {
  copy.hidden = false;
  copy.addEventListener("click", async () => {
    const command = document.querySelector("#linux-command");
    try {
      await navigator.clipboard.writeText(command.textContent);
      copy.textContent = "Copied";
    } catch {
      const selection = window.getSelection();
      selection.selectAllChildren(command);
    }
  });
}
