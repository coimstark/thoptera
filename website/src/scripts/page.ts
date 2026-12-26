// Everything here adds to a page that also works without it.
const root = document.documentElement;

const each = <T extends Element>(selector: string, use: (element: T) => void, from: ParentNode = document) =>
  from.querySelectorAll<T>(selector).forEach(use);

// Segmented controls: one thumb slides to the checked option. Adapted from TablePro's website.
each<HTMLElement>('[data-segments]', (control) => {
  const track = control.querySelector<HTMLElement>('.track')!;
  const thumb = control.querySelector<HTMLElement>('.thumb')!;
  const place = () => {
    const checked = track.querySelector<HTMLElement>('label:has(:checked)');
    if (!checked) return;
    thumb.style.translate = `${checked.offsetLeft}px ${checked.offsetTop}px`;
    thumb.style.width = `${checked.offsetWidth}px`;
    thumb.style.height = `${checked.offsetHeight}px`;
    control.dataset.measured = '';
  };
  control.addEventListener('change', () => {
    control.dataset.chosen = '';
    place();
  });
  control.addEventListener('place', place);
  new ResizeObserver(place).observe(track);
});

const check = (name: string, value: string) => {
  const input = document.querySelector<HTMLInputElement>(`input[name="${name}"][value="${value}"]`);
  if (!input) return;
  input.checked = true;
  input.closest('[data-segments]')?.dispatchEvent(new Event('place'));
};
const watch = (name: string, use: (value: string) => void) =>
  each<HTMLInputElement>(`input[name="${name}"]`, (input) =>
    input.addEventListener('change', () => input.checked && use(input.value)),
  );

// The page's appearance.
const system = matchMedia('(prefers-color-scheme: dark)');
let theme = 'system';
try {
  theme = localStorage.getItem('theme') ?? 'system';
} catch {}
const showcase = document.querySelector<HTMLElement>('[data-showcase]');
const paint = () => {
  const dark = theme === 'dark' || (theme === 'system' && system.matches);
  root.classList.toggle('dark', dark);
  if (showcase && !showcase.dataset.appearance) check('appearance', dark ? 'dark' : 'light');
};
check('theme', theme);
paint();
system.addEventListener('change', paint);
watch('theme', (value) => {
  theme = value;
  try {
    localStorage.setItem('theme', value);
  } catch {}
  paint();
});
watch('appearance', (value) => {
  if (showcase) showcase.dataset.appearance = value;
});

// Tabs with one tab stop and arrow keys. A panel's pictures load when it is first shown.
each<HTMLElement>('[data-tabs]', (group) => {
  const tabs = [...group.querySelectorAll<HTMLButtonElement>('[role=tab]')];
  const vertical = group.querySelector('[role=tablist]')?.getAttribute('aria-orientation') === 'vertical';
  const show = (next: HTMLButtonElement, focus = false) => {
    for (const tab of tabs) {
      const active = tab === next;
      tab.setAttribute('aria-selected', String(active));
      tab.tabIndex = active ? 0 : -1;
      const panel = document.getElementById(tab.getAttribute('aria-controls')!)!;
      if (active) panel.removeAttribute('data-unseen');
      panel.toggleAttribute('data-active', active);
    }
    if (focus) next.focus();
    if (!vertical) {
      const bar = next.parentElement!;
      bar.scrollTo({ left: next.offsetLeft - (bar.clientWidth - next.offsetWidth) / 2, behavior: 'smooth' });
    }
  };
  tabs.forEach((tab, index) => {
    tab.addEventListener('click', () => show(tab));
    tab.addEventListener('keydown', (event) => {
      const last = tabs.length - 1;
      const to = (
        { ArrowRight: index + 1, ArrowDown: index + 1, ArrowLeft: index - 1, ArrowUp: index - 1, Home: 0, End: last } as Record<string, number>
      )[event.key];
      if (to === undefined) return;
      event.preventDefault();
      show(tabs[(to + tabs.length) % tabs.length], true);
    });
  });
});

// Downloads for this computer first.
const names: Record<string, string> = { macos: 'macOS', windows: 'Windows', linux: 'Linux' };
const found = root.dataset.system!;
if (!/Android|iPhone|iPad/.test(navigator.userAgent))
  each<HTMLElement>('[data-download-label]', (label) => (label.textContent = `Download for ${names[found]}`));
check('system', found);
watch('system', (value) => (root.dataset.system = value));

each<HTMLButtonElement>('[data-copy]', (button) => {
  const label = button.textContent!;
  button.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(button.dataset.copy!);
      button.textContent = 'Copied';
    } catch {
      button.textContent = 'Select the text to copy it';
    }
    setTimeout(() => (button.textContent = label), 2000);
  });
});

each<HTMLDetailsElement>('[data-menu]', (menu) => {
  const close = () => (menu.open = false);
  each('nav a', (link) => link.addEventListener('click', close), menu);
  document.addEventListener('click', (event) => !menu.contains(event.target as Node) && close());
  menu.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape') return;
    close();
    menu.querySelector('summary')!.focus();
  });
});
