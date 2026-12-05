// Travailleur de l'émetteur : construit et dessine des bandes (un paquet chacune)
// hors du fil principal. Reçoit {job, g, lo, hi, pre, ac, shift, smart, session, bytesOnly,
// stripes: [{p, type, index, payload}]} et rend {job, stripes: [{p, px}]} (px : pixels RGBA
// de la bande, transférés) ou, si bytesOnly (rendu GPU), {job, stripes: [{p, b}]} (b : octets
// du paquet après Reed-Solomon ; le GPU dessine l'image).
importScripts('codec.js');
let pal = null, palKey = '';
onmessage = (e) => {
  const {job, g, lo, hi, pre, ac, shift, smart, smartw, session, bytesOnly, stripes} = e.data;
  const key = `${g.L},${lo},${hi}`;
  if (key !== palKey && !g.pair) { pal = HDM.palette32(g.L, lo, hi); palKey = key; }
  const out = [];
  for (const s of stripes) {
    const bytes = HDM.buildPacket(g, s.type, session, s.index, s.payload);
    if (bytesOnly) out.push({p: s.p, b: bytes});
    else out.push({p: s.p, px: HDM.renderStripe(g, bytes, pal, pre, ac, {lo, hi, shift, smart, smartw})}); // bande 0 d'une petite image
  }
  postMessage({job, stripes: out}, out.map(o => (o.b || o.px).buffer));
};
