// Optional interoperability test. Set NX_M2_ROOT and DEVECO_SDK_HOME for
// cargo test -p nx-desktop --lib projection_and_m2_fixture.
const assert = require('node:assert/strict')
const { stores } = require('./tests/m2/sqlite.cjs')
const { fixture } = require('./tests/m2/fixture.cjs')
const { Ledger } = require('./entry/src/main/ets/data/rdb/Ledger.ets')
const { pull } = require('./entry/src/main/ets/sync/Pull.ts')
const { Period } = require('./entry/src/main/ets/domain/ledger/Book.ts')
const { status, pages } = JSON.parse(require('node:fs').readFileSync(0, 'utf8'))
const { start, endExcl, sourceRef, dataset } = pages[0]
const sample = fixture(start, endExcl)
function fields(a, b) { assert.deepEqual(Object.keys(a).sort(), Object.keys(b).sort()) }
for (const page of pages) {
  fields(page, sample.pages[0])
  for (const row of page.rows) {
    fields(row, sample.pages[0].rows[0])
    fields(row.tokens, sample.pages[0].rows[0].tokens)
  }
  for (const rate of page.rates) fields(rate, sample.pages[0].rates[0])
}
async function verify() {
  const db = await Ledger.open({}, true, '2026-12-24', 'CNY')
  let index = 0
  await pull({
    session: async () => ({ ...sample.session, sourceRef, dataset }),
    status: async () => status,
    query: async q => {
      assert.equal(q.page, index ? pages[index-1].nextPage : null)
      return pages[index++]
    },
    close() {}
  }, db, new Period(start, endExcl), () => true)
  assert.equal(index, pages.length)
  const sql = stores.get('experience.db').sql
  assert.equal(sql.prepare('SELECT COUNT(*) AS n FROM usage_day WHERE source_id=?')
    .get('desk/' + sourceRef + '/' + dataset).n, 3)
}
verify().catch(error => { console.error(error); process.exitCode = 1 })
