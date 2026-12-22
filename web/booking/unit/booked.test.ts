import { expect, test } from 'vitest';

import { manageUrl } from '../../../crates/api/assets/booked.js';

test('the link of a booking stays inside the pages of its business', () => {
  expect(manageUrl('demo-2', 'abc')).toBe('/b/demo-2/booking#abc');
  expect(manageUrl('/../"><b>?#', 'abc')).toBe('/b/%2F..%2F%22%3E%3Cb%3E%3F%23/booking#abc');
});
