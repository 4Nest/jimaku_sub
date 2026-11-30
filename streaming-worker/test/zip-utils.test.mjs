import test from 'node:test';
import assert from 'node:assert/strict';
import zlib from 'node:zlib';
import { buildZipBuffer } from '../src/zip-utils.mjs';

test('buildZipBuffer produces valid UTF-8 ZIP with Japanese filenames and intact payload', () => {
  const content = '1\r\n00:00:01,000 --> 00:00:03,000\r\nテスト字幕（ルビ）\r\n\r\n';
  const buf = buildZipBuffer([
    { name: '薬屋のひとりごと.S01E01.srt', data: content },
    { name: '薬屋のひとりごと.S01E02.srt', data: content.repeat(5) },
  ]);

  // Local file header signature + EOCD signature
  assert.equal(buf.readUInt32LE(0), 0x04034b50);
  const eocdOffset = buf.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  assert.ok(eocdOffset > 0);
  assert.equal(buf.readUInt16LE(eocdOffset + 10), 2);

  // Verify first entry decompresses cleanly
  const method = buf.readUInt16LE(8);
  const compSize = buf.readUInt32LE(18);
  const nameLen = buf.readUInt16LE(26);
  const name = buf.subarray(30, 30 + nameLen).toString('utf8');
  assert.equal(name, '薬屋のひとりごと.S01E01.srt');
  const rawComp = buf.subarray(30 + nameLen, 30 + nameLen + compSize);
  const restored = method === 8 ? zlib.inflateRawSync(rawComp).toString('utf8') : rawComp.toString('utf8');
  assert.equal(restored, content);
});
