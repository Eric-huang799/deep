'use strict';
function net(p) {
  let d = Math.floor(p / 30);
  if (p >= 60000) d = Math.floor(p / 12);
  return p - d - Math.floor((p * 17 + 5000) / 10000);
}
function direct(seed, count) {
  let p = seed, total = 0;
  for (let i = 0; i < count; i++) {
    p = (p * 73 + 41) % 100003;
    let d = Math.floor(p / 30);
    if (p >= 60000) d = Math.floor(p / 12);
    total += p - d - Math.floor((p * 17 + 5000) / 10000);
  }
  return total;
}
function split(seed, count) {
  let p = seed, total = 0;
  for (let i = 0; i < count; i++) {
    p = (p * 73 + 41) % 100003;
    total += net(p);
  }
  return total;
}
const fn = {direct, split}[process.argv[2]], count = Number(process.argv[3]);
function run(seed) {
  const start = process.hrtime.bigint();
  const value = fn(seed, count);
  const ns = Number(process.hrtime.bigint() - start);
  console.log(JSON.stringify({value,ns}));
}
if (process.argv.length === 5) run(Number(process.argv[4]));
else require('node:readline').createInterface({input:process.stdin}).on('line', l=>run(Number(l)));
