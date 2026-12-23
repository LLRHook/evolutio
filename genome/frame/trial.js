// Silent off-screen trial runner for game and frame candidates.
// Candidates load out of sight and out of hearing; the kernel's /_probe.js reports results.
// Safe to change: iframe dimensions (keep square so lineage portraits stay round and unstretched).

export class TrialRunner {
  constructor(hostEl) {
    this.host = hostEl;
  }

  run(url) {
    if (!this.host || !url) return;
    this.clear();
    const iframe = document.createElement("iframe");
    iframe.src = url;
    iframe.title = "Candidate trial";
    iframe.setAttribute("aria-hidden", "true");
    iframe.tabIndex = -1;
    this.host.appendChild(iframe);
  }

  clear() {
    if (this.host) {
      this.host.innerHTML = "";
    }
  }
}
