const platform = navigator.userAgentData?.platform || navigator.platform || navigator.userAgent;
const mobile = navigator.userAgentData?.mobile
  || /Android|iPhone|iPad|iPod|CrOS/i.test(navigator.userAgent)
  || (/mac/i.test(platform) && navigator.maxTouchPoints > 1);
const os = /win/i.test(platform) ? "windows" : /mac/i.test(platform) ? "macos" : /linux/i.test(platform) ? "linux" : null;

const recommended = document.getElementById("recommended-installer");
const all = document.getElementById("all-installers");
const selection = mobile ? document.getElementById("browser-option") : os && document.getElementById(`${os}-installer`);
if (recommended && all instanceof HTMLDetailsElement && selection) {
  recommended.append(selection instanceof HTMLTemplateElement ? selection.content.cloneNode(true) : selection);
  all.open = false;
}

const copy = document.getElementById("copy-command");
const command = document.getElementById("linux-command");
if (copy instanceof HTMLButtonElement && command && navigator.clipboard) {
  copy.hidden = false;
  copy.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(command.textContent);
      copy.textContent = "Copied";
    } catch {
      window.getSelection()?.selectAllChildren(command);
    }
  });
}
