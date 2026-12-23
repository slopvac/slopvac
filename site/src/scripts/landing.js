// The landing page's behaviour: the before-and-after switch, the finding notes and the copy
// buttons. scripts/docs/starlight.py writes the markup; without this script the page shows
// the "before" sheet with its first note.
const views = document.querySelectorAll('.seg button[data-view]');
for (const button of views) {
  button.addEventListener('click', () => {
    for (const other of views) {
      other.setAttribute('aria-pressed', String(other === button));
    }
    for (const panel of document.querySelectorAll('[data-panel]')) {
      panel.hidden = panel.dataset.panel !== button.dataset.view;
    }
  });
}

const hits = document.querySelectorAll('.sentence button[data-hit]');
for (const hit of hits) {
  hit.addEventListener('click', () => {
    for (const other of hits) {
      other.setAttribute('aria-expanded', String(other === hit));
    }
    for (const note of document.querySelectorAll('[data-note]')) {
      note.hidden = note.dataset.note !== hit.dataset.hit;
    }
  });
}

// A button keeps its visible label and its accessible name. The result shows in the button's
// `.copy-result` element and is announced here, in a polite live region.
const copyStatus = document.getElementById('copy-status');
const announce = (message) => {
  copyStatus.textContent = '';
  // A fresh text node each time, so a repeated result is announced again.
  setTimeout(() => { copyStatus.textContent = message; }, 50);
};

for (const button of document.querySelectorAll('button[data-copy]')) {
  const result = button.querySelector('.copy-result');
  button.addEventListener('click', () => {
    const text = document.getElementById(button.dataset.copy).textContent.trim();
    const done = (state, message, spoken) => {
      button.dataset.state = state;
      result.textContent = message;
      announce(spoken);
      setTimeout(() => {
        delete button.dataset.state;
        result.textContent = '';
      }, 2000);
    };
    if (!navigator.clipboard) {
      done('fail', 'Copy unavailable', 'Copy failed: the clipboard is unavailable');
      return;
    }
    navigator.clipboard.writeText(text).then(
      () => done('done', 'Copied', 'Copied to the clipboard'),
      () => done('fail', 'Copy unavailable', 'Copy failed: the clipboard refused the text'),
    );
  });
}
