// SPDX-License-Identifier: RPL-1.5
// TCP proxy adding one-way delay D ms each direction (RTT = 2D) and a connect RTT: node lat.js listenPort targetPort D
const net = require('net');
const [lp, tp, d] = process.argv.slice(2).map(Number);
net.createServer((c) => {
  c.setNoDelay(true);
  let up = null; const pend = [];
  setTimeout(() => {
    up = net.connect(tp, '127.0.0.1', () => { up.setNoDelay(true); pend.forEach((b) => up.write(b)); pend.length = 0; });
    up.on('data', (b) => { up.pause(); setTimeout(() => { c.write(b) ? up.resume() : c.once('drain', () => up.resume()); }, d); });
    up.on('end', () => setTimeout(() => c.end(), d));
    up.on('error', () => c.destroy());
  }, 2 * d);
  c.on('data', (b) => setTimeout(() => (up && up.connecting === false ? up.write(b) : pend.push(b)), d));
  c.on('end', () => setTimeout(() => up && up.end(), d));
  c.on('error', () => up && up.destroy());
}).listen(lp, '127.0.0.1');
