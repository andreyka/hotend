const one = selector => document.querySelector(selector);
const many = selector => [...document.querySelectorAll(selector)];
const menu = one('.menu');
const nav = one('#nav');
const expanded = () => menu.getAttribute('aria-expanded') === 'true';

function setMenu(open) {
  menu.setAttribute('aria-expanded', String(open));
  if (open) nav.querySelector('a').focus({preventScroll: true});
}
menu.addEventListener('click', () => setMenu(!expanded()));
document.addEventListener('click', event => {
  if (!menu.contains(event.target)) setMenu(false);
});
document.addEventListener('focusin', event => {
  if (!event.target.closest('.mast')) setMenu(false);
});
document.addEventListener('keydown', event => {
  if (event.key === 'Escape' && expanded()) {
    setMenu(false);
    menu.focus();
  }
});
matchMedia('(max-width:760px)').addEventListener('change', () => setMenu(false));

const part = one('#part');
const views = {
  solid: ['solid.webp', part.alt],
  drawing: ['drawing.svg', 'Dimensioned line drawing showing hidden edges and the four recessed mounting holes.'],
  section: ['section.webp', 'Cutaway of the bearing mount showing the 32 mm through bore.']
};
let viewId = 0;
for (const button of many('[data-view]')) {
  button.addEventListener('click', async () => {
    const id = ++viewId;
    const [file, alt] = views[button.dataset.view];
    const next = new Image();
    next.src = '/assets/' + file;
    one('#view-status').textContent = 'Loading view…';
    try {
      await next.decode();
      if (id !== viewId) return;
      part.src = next.src;
      part.alt = alt;
      for (const item of many('[data-view]')) item.setAttribute('aria-pressed', String(item === button));
      one('#view-status').textContent = alt;
    } catch {
      if (id === viewId) one('#view-status').textContent = 'Could not load the view. Please try again.';
    }
  });
}

const screenImage = one('#screen');
const imageLink = one('#screen-link');
const imageDialog = one('#image-dialog');
const steps = many('.steps details');
function switchStep(item) {
  if (!item.open) return;
  for (const other of steps) if (item !== other) other.open = false;
  screenImage.src = '/assets/' + item.dataset.image + '.png';
  screenImage.alt = item.dataset.alt;
  imageLink.href = screenImage.src;
}
for (const step of steps) step.addEventListener('toggle', () => switchStep(step));

function showImage(event) {
  if (!imageDialog.showModal || event.metaKey || event.ctrlKey || event.shiftKey) return;
  event.preventDefault();
  one('#image-dialog img').src = screenImage.src;
  one('#image-dialog img').alt = screenImage.alt;
  one('#full').href = screenImage.src;
  imageDialog.showModal();
}
imageLink.addEventListener('click', showImage);
one('.enlarge').addEventListener('click', showImage);
for (const dialog of many('dialog')) {
  dialog.querySelector('.close').addEventListener('click', () => dialog.close());
  dialog.addEventListener('click', e => {
    if (e.target !== dialog) return;
    const box = dialog.getBoundingClientRect();
    if (e.clientX < box.left || e.clientX > box.right || e.clientY < box.top || e.clientY > box.bottom) dialog.close();
  });
}

const viewer = one('#viewer');
const feedback = one('#viewer-status');
const still = one('.viewport img');
const controls = many('.zoom button');
let current, epoch = 0;
async function showViewer() {
  const id = ++epoch;
  // A fresh canvas keeps late loads from drawing into a reopened dialog.
  const old = one('.viewport canvas');
  const canvas = old.cloneNode(false);
  canvas.hidden = false;
  old.replaceWith(canvas);
  still.hidden = true;
  one('.tools').hidden = true;
  feedback.textContent = 'Loading 3D model…';
  viewer.showModal();
  try {
    const {mount} = await import('./orbit.js');
    if (epoch !== id || !viewer.open) return;
    const scene = await mount(canvas, '/assets/block.stl');
    if (epoch !== id || !viewer.open) {
      scene.destroy();
      return;
    }
    current = scene;
    feedback.textContent = '';
    one('.tools').hidden = false;
    canvas.focus({preventScroll:true});
  } catch {
    if (epoch !== id || !viewer.open) return;
    canvas.hidden = true;
    still.src = '/assets/solid.webp';
    still.hidden = false;
    feedback.textContent = '3D view unavailable. Download the STEP file to inspect the part.';
  }
}
viewer.addEventListener('close', () => {
  ++epoch;
  current?.destroy();
  current = undefined;
});
controls[0].addEventListener('click', () => current?.zoom(1/1.2));
controls[1].addEventListener('click', () => current?.zoom(1.2));
controls[2].addEventListener('click', () => current?.reset());
for (const button of many('[data-open-3d]')) {
  if (viewer.showModal) button.addEventListener('click', showViewer);
  else button.hidden = true;
}

const copy = one('#copy');
let copyTimer;
copy.addEventListener('click', async () => {
  let message;
  try {
    await navigator.clipboard.writeText(one('#hash').textContent.trim());
    message = 'Copied!';
  } catch {
    const range = document.createRange();
    range.selectNodeContents(one('#hash'));
    const selection = getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
    message = 'Copy selection';
  }
  one('#copy span').textContent = message;
  one('#copy-status').textContent = message;
  clearTimeout(copyTimer);
  copyTimer = setTimeout(() => {
    one('#copy span').textContent = 'Copy SHA-256';
    one('#copy-status').textContent = '';
  }, 2400);
});

document.documentElement.classList.add('js');

