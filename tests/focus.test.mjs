// Exercise the local browser prompts without a keyboard, HID, or Windows.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

const html = readFileSync(new URL('./fixtures/focus.html', import.meta.url), 'utf8').replaceAll('\r\n', '\n')
const nonce = '0123456789abcdef'.repeat(2)
assert.equal(html.split('__GLANCE_NONCE__').length, 2)
assert.match(html, /default-src 'none'/)
assert.doesNotMatch(html, /role="timer"|setInterval/)
assert.match(html, /base-uri 'none'; form-action 'none'/)
assert.match(html, /<textarea id="editor" lang="ko" spellcheck="false" autocomplete="off"[^>]*disabled>/)
assert.doesNotMatch(html, /\b(?:src|href)=|\b(?:fetch|sendBeacon|localStorage|sessionStorage|clipboard|innerHTML|console|value|cookie|indexedDB)\b/)
function block(name) {
  const body = html.split('<' + name + '>')[1].split('</' + name + '>')[0]
  const hash = createHash('sha256').update(body).digest('base64')
  assert.ok(html.includes(name + "-src 'sha256-" + hash + "'"), 'CSP hash for ' + name)
  assert.ok(!body.includes('__GLANCE_NONCE__'))
  return body
}
block('style')
const script = block('script')
assert.doesNotMatch(script, /\.key\b|\.keyCode\b|\.data\b|\.which\b/)
assert.deepEqual([...script.matchAll(/e\.code [!=]== '([A-Za-z]+)'/g)].map(m => m[1]),
  ['Escape', 'Enter', 'NumpadEnter'])

function fixture(token = nonce) {
  let clock = 50, nextId = 1
  const timers = new Map()
  function tick(ms) {
    clock += ms
    for (const [id, timer] of timers) {
      if (timer.when <= clock && timers.delete(id)) timer.fn()
    }
  }
  function element() {
    const listeners = new Map()
    return {
      dataset: {},
      setAttribute(name, value) { this[name] = value },
      addEventListener(name, fn) {
        assert.ok(['mousedown', 'click', 'blur', 'pagehide', 'keydown', 'visibilitychange'].includes(name))
        listeners.set(name, fn)
      },
      emit(name, extra = {}) {
        let prevented = false
        listeners.get(name)({ isTrusted: true, target: this, preventDefault() { prevented = true }, ...extra })
        return prevented
      }
    }
  }
  const ids = new Map([...html.matchAll(/id="(\w+)"/g)].map(m => [m[1], element()]))
  const editor = ids.get('editor')
  const window = element()
  const document = Object.assign(element(), {
    documentElement: { dataset: { glance: token } },
    visibilityState: 'visible',
    hasFocus: () => true,
    activeElement: null,
    getElementById: id => ids.get(id)
  })
  editor.focus = () => { document.activeElement = editor }
  runInNewContext(script, {
    document, window, performance: { now: () => clock },
    setTimeout(fn, ms) {
      assert.ok(ms > 0)
      timers.set(++nextId, { fn, when: clock + ms })
      return nextId
    },
    clearTimeout(id) { timers.delete(id) }
  })
  return {
    document, window, editor, tick,
    choose(mode, extra) {
      const button = ids.get(mode === 'H' ? 'hangul' : 'english')
      assert.ok(button.emit('mousedown')) // keep the editor focused
      button.emit('click', extra)
    },
    key(code, extra) { return window.emit('keydown', { target: editor, code, ...extra }) },
    sequence() { return ['first', 'second', 'last'].map(id => ids.get(id).textContent) },
    state(s) {
      assert.equal(document.title, 'Glance-' + token + '-' + s + ' 브라우저 한영 시험')
      assert.equal(document.documentElement.dataset.state, s)
      assert.equal(editor.disabled, s === 'X0')
      if (s === 'X0' || s.endsWith('6')) assert.equal(timers.size, 0)
    }
  }
}

{
  const f = fixture()
  f.state('W0')
  assert.equal(f.document.activeElement, f.editor)
  assert.ok(f.key('Enter'))
  f.choose('H', { isTrusted: false })
  f.key('Enter')
  f.state('W0')
  f.choose('H')
  f.state('W0')
  f.key('Enter', { repeat: true })
  f.key('Enter', { isTrusted: false })
  f.key('Enter', { target: f.window })
  f.key('Lang1')
  f.state('W0')
  f.document.activeElement = null
  f.key('Enter')
  f.state('W0')
  f.editor.focus()
  f.document.hasFocus = () => false
  f.key('Enter')
  f.state('W0')
  f.document.hasFocus = () => true
  f.document.visibilityState = 'hidden'
  f.key('Enter')
  f.state('W0')
}

// The starting selection controls guidance only. Even long pauses, extra
// keypresses, and expired legacy phase times cannot advance the page.
for (const mode of ['H', 'E']) {
  const f = fixture()
  const other = mode === 'H' ? 'E' : 'H'
  f.choose(other)
  f.choose(mode)
  assert.equal(f.document.activeElement, f.editor)
  f.tick(119999)
  f.state('W0')
  assert.ok(f.key(mode === 'E' ? 'NumpadEnter' : 'Enter'))
  f.state(mode + '0')
  f.tick(1999)
  assert.ok(f.key('Enter')) // pointer binding, no newline or early finish
  f.state(mode + '0')
  f.tick(1)
  f.state(mode + '1')
  const initial = mode === 'H' ? '파란색' : '주황색'
  const changed = mode === 'H' ? '주황색' : '파란색'
  assert.deepEqual(f.sequence(), [initial + '이 켜지면', changed + '으로 바뀌면', initial + '으로 돌아오면'])
  f.choose(other)
  for (const ms of [6000, 5000, 5000, 5000, 5000, 21999]) {
    assert.equal(f.key('Lang1'), false)
    f.tick(ms)
    f.state(mode + '1')
  }
  f.key('Enter', { repeat: true })
  f.key('Enter', { isTrusted: false })
  f.key('Enter', { target: f.window })
  f.state(mode + '1')
  assert.ok(f.key(mode === 'E' ? 'Enter' : 'NumpadEnter'))
  f.state(mode + '6')
  f.key('Enter')
  f.tick(60000)
  f.state(mode + '6')
}

// No transition required. Users can end with Enter even if no lights appear.
{
  const f = fixture()
  f.choose('E')
  f.key('Enter')
  f.tick(2000)
  f.key('Enter')
  f.state('E6')
}

for (const interrupt of [
  f => f.key('Escape'),
  f => f.window.emit('pagehide'),
  f => f.window.emit('blur'),
  f => f.editor.emit('blur'),
  f => { f.document.visibilityState = 'hidden'; f.document.emit('visibilitychange') },
  f => f.tick(48000) // safety limit starts at first Enter
]) {
  const f = fixture()
  f.choose('H')
  f.key('Enter')
  f.tick(2000)
  interrupt(f)
  f.state('X0')
  f.choose('E')
  f.key('Enter')
  f.tick(60000)
  f.state('X0')
}

// Reject focus changes and delayed handoff before showing the instructions.
for (const pause of [
  f => { f.document.activeElement = null; f.tick(2000) },
  f => { f.document.hasFocus = () => false; f.tick(2000) },
  f => f.tick(50000)
]) {
  const f = fixture()
  f.choose('E')
  f.key('Enter')
  pause(f)
  f.state('X0')
}

fixture('invalid').state('X0')
for (const stop of [f => f.tick(120000), f => f.key('Escape'), f => f.editor.emit('blur')]) {
  const f = fixture()
  f.choose('E')
  stop(f)
  f.key('Enter')
  f.state('X0')
}
console.log('PASS · offline IME prompts, CSP, focus, trusted H/E selection + Enter, self-paced ending, cancellation and expiry')
