module.exports = {
  onload(oxelis) {
    const get = (k, d) => oxelis.settings.get(k) || d;
    oxelis.theme.set({ accent: get('accent', '#ffb300'), bar: get('bar', '#2a1f0d') });
    oxelis.layout.set({ barPosition: get('position', 'top') });
  },
};
