module.exports = {
  onload(oxelis) {
    oxelis.ui.addPanel({
      id: 'stats', when: 'result', title: oxelis.t('stats.title'), icon: 'Σ', group: 'recognize', anchor: 'right',
      render(sel) {
        const on = (k) => oxelis.settings.get(k) !== 'false';
        const out = on('show_area') ? [oxelis.t('stats.area', sel.w, sel.h)] : [];
        const text = oxelis.app.text();
        if (text == null) return out.concat(oxelis.t('stats.after'));
        const lines = text.split('\n').filter((l) => l.trim() !== '').length;
        const words = (text.match(/[A-Za-z0-9_]+|[一-鿿]/g) || []).length;
        return out
          .concat(on('show_lines') ? [oxelis.t('stats.lines', lines)] : [])
          .concat(on('show_words') ? [oxelis.t('stats.words', words)] : [])
          .concat(on('show_chars') ? [oxelis.t('stats.chars', [...text.replace(/\s/g, '')].length)] : []);
      },
    });
  },
};
