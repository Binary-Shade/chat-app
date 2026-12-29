// A browser has no bump to report.
export async function* bumps() {
  yield { count: 0, ready: false }
}
