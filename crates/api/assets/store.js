// What this device remembers of one business. The storage may be blocked,
// full or edited by hand: then it remembers less, and nothing fails.

/**
 * @typedef {{ id: string, token: string, expires: string, start: string, end: string, service: string, staff: string }} Saved
 * @typedef {{ name: string, phone: string, email: string }} Customer
 * @typedef {{ bookings: Saved[], customer: Customer | null }} Memory
 */

const TOKEN = /^[0-9a-f]{64}$/i;

/** @param {any} value @param {string[]} fields */
const hasTexts = (value, fields) =>
  Boolean(value) && fields.every((field) => typeof value[field] === 'string');

/** @param {string} slug @param {() => number} now */
export function openStore(slug, now = Date.now) {
  const name = `tempro:${slug}`;

  /** @returns {Memory} */
  function read() {
    let found;
    try {
      found = JSON.parse(localStorage.getItem(name) ?? 'null');
    } catch {
      // Blocked or corrupt.
    }
    const bookings = Array.isArray(found?.bookings) ? found.bookings : [];
    return {
      bookings: bookings.filter(
        (/** @type {any} */ b) =>
          hasTexts(b, ['id', 'token', 'expires', 'start', 'end', 'service', 'staff']) &&
          TOKEN.test(b.token) &&
          Date.parse(b.start) > 0 &&
          Date.parse(b.expires) > now(),
      ),
      customer: hasTexts(found?.customer, ['name', 'phone', 'email']) ? found.customer : null,
    };
  }

  /** @param {(memory: Memory) => void} change */
  function update(change) {
    const memory = read();
    change(memory);
    try {
      if (memory.bookings.length || memory.customer) {
        localStorage.setItem(name, JSON.stringify(memory));
      } else {
        localStorage.removeItem(name);
      }
    } catch {
      // Blocked or full.
    }
  }

  // Forgets what has expired.
  update(() => {});

  return {
    read,
    /** Bookings that have not ended, the next one first. */
    upcoming: () =>
      read()
        .bookings.filter((b) => Date.parse(b.end) > now())
        .sort((a, b) => Date.parse(a.start) - Date.parse(b.start)),
    /** @param {string} id */
    tokenOf: (id) => read().bookings.find((b) => b.id === id)?.token ?? null,
    /**
     * Remembers a booking, or forgets it when it is cancelled.
     * @param {import('./dom.js').Booking} booking
     * @param {string} token
     */
    keep(booking, token) {
      update((memory) => {
        memory.bookings = memory.bookings.filter((b) => b.id !== booking.id);
        if (booking.status === 'cancelled') return;
        memory.bookings.push({
          id: booking.id,
          token,
          expires: booking.manage_token_expires_at,
          start: booking.start,
          end: booking.end,
          service: booking.service.name,
          staff: booking.staff.name ?? '',
        });
      });
    },
    /** @param {string} token */
    drop(token) {
      update((memory) => {
        memory.bookings = memory.bookings.filter((b) => b.token !== token);
      });
    },
    /** @param {Customer} customer */
    keepCustomer: (customer) => update((memory) => (memory.customer = customer)),
    forget: () => update((memory) => Object.assign(memory, { bookings: [], customer: null })),
  };
}

/** @typedef {ReturnType<typeof openStore>} Store */
