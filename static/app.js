// Keyboard shortcuts: j/k move through Articles, o/Enter opens, s toggles
// Starred, m toggles Read. On an Article page s and m act on that Article.
(() => {
  const items = () => [...document.querySelectorAll('.article[data-article-id]')];
  let cursor = -1;

  const select = (i) => {
    const list = items();
    if (!list.length) return;
    cursor = Math.max(0, Math.min(i, list.length - 1));
    list.forEach((el, j) => el.classList.toggle('selected', j === cursor));
    list[cursor].scrollIntoView({ block: 'nearest' });
  };

  const current = () =>
    items()[cursor] || document.querySelector('article[data-article-id]');

  const post = (id, action) =>
    fetch(`/articles/${id}/${action}`, { method: 'POST', headers: { 'HX-Request': 'true' } });

  document.addEventListener('keydown', (e) => {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.target.closest('input, textarea, select, button')) return;
    const el = current();
    switch (e.key) {
      case 'j': select(cursor + 1); break;
      case 'k': select(cursor - 1); break;
      case 'o':
      case 'Enter':
        if (el && el.matches('.article')) el.querySelector('a.title').click();
        else return;
        break;
      case 's':
        if (!el) return;
        post(el.dataset.articleId, el.classList.toggle('starred') ? 'star' : 'unstar');
        break;
      case 'm':
        if (!el) return;
        post(el.dataset.articleId, el.classList.toggle('read') ? 'read' : 'unread');
        break;
      default:
        return;
    }
    e.preventDefault();
  });
})();
