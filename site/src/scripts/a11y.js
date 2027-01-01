// Accessibility fixes for the Starlight pages that only the browser can decide, because they
// depend on the layout (the landing page gets its attributes from scripts/docs/starlight.py).
//
// A code block or table that scrolls sideways is a named tab stop, so that a keyboard can
// scroll it (axe scrollable-region-focusable). Expressive Code gives a scrolling <pre>
// role="region" with no name, and every such block is then the same landmark
// (landmark-unique), so it becomes a group. The search button shows "Search Ctrl K" with
// no space between its parts, and its name is only "Search": space the parts and name it
// after what it shows (label-content-name-mismatch).
const scrollers = document.querySelectorAll('.sl-markdown-content :is(pre, table)');
const headings = [...document.querySelectorAll('main :is(h1, h2, h3, h4)')];

function nameOf(block) {
  if (block.tagName === 'PRE') {
    return block.closest('figure')?.querySelector('figcaption')?.textContent.trim() || 'Code block';
  }
  const above = headings.findLast(
    (heading) => heading.compareDocumentPosition(block) & Node.DOCUMENT_POSITION_FOLLOWING,
  );
  return above ? `Table: ${above.textContent.trim()}` : 'Table';
}

function sync(block) {
  const scrolls = block.scrollWidth > block.clientWidth;
  const wanted = { tabindex: '0', 'aria-label': nameOf(block) };
  if (block.tagName === 'PRE') wanted.role = 'group';
  for (const [name, value] of Object.entries(wanted)) {
    if (!scrolls) block.removeAttribute(name);
    else if (block.getAttribute(name) !== value) block.setAttribute(name, value);
  }
}

const resized = new ResizeObserver((entries) => {
  for (const { target } of entries) sync(target.closest('pre, table'));
});
// Expressive Code sets role="region" from its own timer; turn it into the group again.
const relabelled = new MutationObserver((records) => {
  for (const { target } of records) {
    if (target.getAttribute('role') === 'region') sync(target);
  }
});

for (const block of scrollers) {
  sync(block);
  resized.observe(block);
  if (block.firstElementChild) resized.observe(block.firstElementChild);
  relabelled.observe(block, { attributeFilter: ['role'] });
}
// A web font that arrives late can widen the text without resizing the block.
document.fonts.ready.then(() => scrollers.forEach(sync));

const search = document.querySelector('button[data-open-modal]');
const keys = [...(search?.querySelectorAll('kbd kbd') ?? [])];
if (keys.length) {
  // Whitespace between flex items takes no room.
  for (const part of [keys[0].parentElement, ...keys]) part.before(' ');
  const shown = keys.map((key) => key.textContent);
  search.setAttribute('aria-label', [search.getAttribute('aria-label'), ...shown].join(' '));
}
