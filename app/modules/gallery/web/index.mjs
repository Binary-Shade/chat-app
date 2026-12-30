// A browser has no gallery: every photo is reported as not saved.
export async function* saves(job, urls) {
  const total = urls.split('\n').filter(Boolean).length
  yield { done: 0, failed: total, total, running: false }
}
