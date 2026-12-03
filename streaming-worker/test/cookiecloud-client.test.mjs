import test from 'node:test';
import assert from 'node:assert/strict';
import {
  decryptCookieCloudPayload,
  encryptCookieCloudPayloadForTest,
  extractPlatformCookiesFromCookieCloud,
} from '../src/cookiecloud-client.mjs';

test('CookieCloud encrypt/decrypt roundtrip matches legacy CryptoJS format', () => {
  const uuid = 'TestUUID1234567890abcd';
  const pwd = 'MySecretPassword!';
  const plain = {
    cookie_data: {
      'netflix.com': [
        { name: 'NetflixId', value: 'nf-token', domain: '.netflix.com', path: '/', secure: true, httpOnly: true, expirationDate: 2999999999 },
      ],
      'example.com': [
        { name: 'foo', value: 'bar', domain: '.example.com', path: '/', secure: false, httpOnly: false, expirationDate: 2999999999 },
      ],
    },
    local_storage_data: {},
  };
  const enc = encryptCookieCloudPayloadForTest(plain, uuid, pwd);
  const dec = decryptCookieCloudPayload(enc, uuid, pwd);
  assert.deepEqual(dec, plain);

  assert.throws(() => decryptCookieCloudPayload(enc, uuid, 'wrong-password'), /解密失败/);
});

test('extractPlatformCookiesFromCookieCloud filters supported platforms and ignores expired cookies', () => {
  const extracted = extractPlatformCookiesFromCookieCloud({
    '.netflix.com': [
      { name: 'NetflixId', value: 'v1', domain: '.netflix.com', path: '/', secure: true, httpOnly: true, expirationDate: 2999999999 },
      { name: 'old', value: 'v0', domain: '.netflix.com', path: '/', secure: true, httpOnly: false, expirationDate: 1000 },
    ],
    '.amazon.co.jp': [
      { name: 'at-acbjp', value: 'a1', domain: '.amazon.co.jp', path: '/', secure: true, httpOnly: true, expirationDate: 2999999999 },
    ],
    'abema.tv': [
      { name: 'abema_uid', value: 'b1', domain: 'abema.tv', path: '/', secure: true, httpOnly: false, session: true },
    ],
    'google.com': [
      { name: 'NID', value: 'g1', domain: '.google.com', path: '/', secure: true, httpOnly: true, expirationDate: 2999999999 },
    ],
  });
  assert.equal(extracted.netflix.length, 1);
  assert.equal(extracted.netflix[0].name, 'NetflixId');
  assert.equal(extracted.amazon.length, 1);
  assert.equal(extracted.amazon[0].name, 'at-acbjp');
  assert.equal(extracted.abema.length, 1);
  assert.equal(extracted.abema[0].expires, 0);
});
