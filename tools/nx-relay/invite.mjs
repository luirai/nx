import { createHash, randomBytes, timingSafeEqual } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, realpathSync, renameSync, rmSync, rmdirSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const hostsPath = process.env.NX_HOSTS || 'hosts.json';
const invitesPath = process.env.NX_RELAY_INVITES_PATH || join(dirname(hostsPath), 'invites.json');
const hash = value => createHash('sha256').update(value).digest('base64url');
const random = n => randomBytes(n).toString('base64url');
const alphabet = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';
const iso = () => new Date().toISOString();

export function quota(name, fallback, ceiling) {
  const n = Number(process.env['NX_RELAY_GUEST_' + name] ?? fallback);
  if (!Number.isInteger(n) || n < 0 || n > ceiling) throw Error('Invalid guest quota: ' + name);
  return n;
}
const maxGuests = quota('MAX_HOSTS', 32, 10000);

export function readHosts() {
  const hosts = JSON.parse(readFileSync(hostsPath, 'utf8'));
  if (!hosts || typeof hosts !== 'object' || Array.isArray(hosts)) throw Error('Invalid registry');
  for (const [id, row] of Object.entries(hosts)) {
    const sum = typeof row === 'string' ? row : row?.hash;
    if (!/^[\w-]{22}$/.test(id) || Buffer.from(id, 'base64url').toString('base64url') !== id ||
        typeof sum !== 'string' || !/^[\w-]{43}$/.test(sum) ||
        Buffer.from(sum, 'base64url').toString('base64url') !== sum ||
        (row.tier !== undefined && !['vip', 'guest'].includes(row.tier))) throw Error('Invalid host');
  }
  return hosts;
}

function atomic(path, data) {
  const temp = path + '.' + random(12) + '.tmp';
  try {
    writeFileSync(temp, JSON.stringify(data, null, 2) + '\n', {flag:'wx', mode:0o600, flush:true});
    renameSync(temp, path);
  } finally { rmSync(temp, {force:true}); }
}

// Serialize CLI and server mutations. Charge the use before publishing a host,
// so even an interrupted write cannot issue a second single-use credential.
function transaction(run) {
  const lock = hostsPath + '.lock';
  mkdirSync(lock, {mode:0o700});
  try {
    let invites;
    try { invites = JSON.parse(readFileSync(invitesPath, 'utf8')); }
    catch (err) { if (err.code !== 'ENOENT') throw err; invites = []; }
    if (!Array.isArray(invites) || resolve(hostsPath) === resolve(invitesPath)) throw Error();
    const hosts = readHosts();
    const before = JSON.stringify(invites);
    return run(invites, hosts, (publish = false) => {
      atomic(invitesPath, invites);
      if (publish) {
        try { atomic(hostsPath, hosts); }
        catch (err) { atomic(invitesPath, JSON.parse(before)); throw err; }
      }
    });
  } finally { rmdirSync(lock); }
}

export function redeem(code) {
  if (typeof code !== 'string' || !/^NX(?:-[A-Z2-9]{4}){4}$/.test(code)) return null;
  const digest = Buffer.from(hash(code), 'base64url');
  return transaction((invites, hosts, save) => {
    let invite;
    for (const row of invites) {
      if (timingSafeEqual(digest, Buffer.from(row.codeHash, 'base64url'))) invite = row;
    }
    if (!invite || invite.revoked || !(Date.parse(invite.expiresAt) > Date.now()) ||
        !Number.isSafeInteger(invite.usedCount) || invite.usedCount < 0 ||
        !(invite.usedCount < invite.maxUses) || !['vip','guest'].includes(invite.tier)) return null;
    const {tier, label, id:inviteId} = invite;
    if (tier === 'guest' && Object.values(hosts).filter(h => h.tier === 'guest').length >= maxGuests)
      return null;
    const hostId = random(16), secret = randomBytes(32);
    if (Object.hasOwn(hosts, hostId)) throw Error();
    hosts[hostId] = {hash:hash(secret), tier, label, inviteId, createdAt:iso()};
    invite.usedCount++;
    invite.hostIds.push(hostId);
    save(true);
    return {hosts, credential:{hostId, secret:secret.toString('base64url'), tier}};
  });
}

function cli() {
  const [action, target] = process.argv.slice(2);
  const {values} = parseArgs({
    args:process.argv.slice(action === 'revoke' ? 4 : 3),
    options:Object.fromEntries(['label','uses','expires','tier','pid'].map(k => [k,{type:'string'}]))
  });
  if (action === 'revoke' && !target) throw Error();
  const pid = Number(values.pid);
  if (values.pid !== undefined && (action !== 'revoke' || !Number.isSafeInteger(pid) || pid <= 1)) throw Error();
  transaction((invites, hosts, save) => {
    if (action === 'create') {
      const {label='', tier='guest', expires='7d', uses='1'} = values;
      const maxUses = Number(uses);
      const match = /^([1-9]\d*)([smhd])$/.exec(expires);
      if (!match || !Number.isSafeInteger(maxUses) || maxUses < 1 || label.length > 128 ||
          !['guest','vip'].includes(tier)) throw Error();
      const expiresAt = new Date(Date.now() + Number(match[1])*{s:1000,m:60000,h:3600000,d:86400000}[match[2]]).toISOString();
      const code = 'NX-' + Array.from(randomBytes(16), b => alphabet[b & 31]).join('').match(/.{4}/g).join('-');
      const id = 'i_' + random(12);
      invites.push({id, codeHash:hash(code), label, tier, maxUses, usedCount:0, expiresAt, revoked:false, createdAt:iso(), hostIds:[]});
      save();
      console.log(id, code, '在桌面端「云中继」填写地址和邀请码。');
    } else if (action === 'list') {
      for (const {id,label,tier,maxUses,usedCount,expiresAt,revoked,hostIds} of invites)
        console.log(JSON.stringify({id,label,tier,maxUses,usedCount,expiresAt,revoked,
          hosts:hostIds.map(hostId => ({hostId, active:hosts[hostId]?.inviteId === id}))}));
    } else if (action === 'revoke') {
      const invite = invites.find(i => i.id === target || i.hostIds.includes(target));
      if (!invite) throw Error();
      invite.revoked = true;
      for (const id of invite.hostIds) if (hosts[id]?.inviteId === invite.id) delete hosts[id];
      save(true);
      if (pid) process.kill(pid, 'SIGHUP');
    } else throw Error();
  });
}

if (process.argv[1] && existsSync(process.argv[1]) && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { cli(); }
  catch { console.error('操作失败，请检查参数、登记文件、写权限和进程状态。'); process.exitCode = 1; }
}
