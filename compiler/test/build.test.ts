// The build file's helpers: what a program reads of its prelude.
import test from 'node:test';
import assert from 'node:assert/strict';
import { topLevelFields } from '../src/build.ts';

test('a prelude is read for the fields a program needs, the rest skipped unparsed', () => {
  const value = {
    version: 1,
    globals: { 'a#b': { fn: { body: [{ k: 'lit', v: 'a "quoted" } ] { [ string\\ é' }] } }, n: [1, -2.5e3, true, null] },
    exposed: { '@acme/ui': 'ui.ts' },
    modules: { 'ui.ts': { Button: { k: 'ref', id: 'ui.ts#Button@0' } } },
    sources: ['}{'],
  };
  for (const text of [JSON.stringify(value), JSON.stringify(value, null, 2)]) {
    assert.deepEqual(topLevelFields(text, ['exposed', 'exposedBoot', 'modules']), { exposed: value.exposed, modules: value.modules });
    assert.deepEqual(topLevelFields(text, ['version', 'sources', 'globals']), { version: 1, sources: value.sources, globals: value.globals });
  }
  assert.deepEqual(topLevelFields('{}', ['exposed']), {});
});
