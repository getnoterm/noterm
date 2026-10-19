/**
 * View Transitions wrapper: run the update directly when unsupported, or go
 * through the browser's morph animation when supported. The card ↔ detail
 * page share the view-transition-name "active-project-card"; CSS rules live
 * in style.css.
 *
 * Orchestration contract (aligned with the design prototype):
 * 1. The caller must apply the anchor class to the old-view element
 *    **before** entering this function (the browser snapshots the old state
 *    first, then runs the callback); the Promise returned here resolves
 *    only after the animation ends, and the caller cleans the anchor up in
 *    its then, so leftovers can't corrupt the next morph's starting point.
 * 2. State changes made in the callback must land **instantly** — the
 *    switched elements must not carry CSS/Vue transitions: during the morph
 *    the real DOM is covered by snapshots, in-flight transitions are
 *    invisible, and the new snapshot would capture the transition's
 *    starting point, guaranteeing a hard cut at the reveal (the root cause
 *    of the pop at the end of morphs). Animation is always the snapshots'
 *    job.
 */
import { nextTick } from "vue"

type ViewTransitionCapableDocument = Document & {
  startViewTransition?: (update: () => void | Promise<void>) => { finished: Promise<unknown> }
}

export async function withViewTransition(update: () => void | Promise<void>): Promise<void> {
  const doc = document as ViewTransitionCapableDocument
  // Vestibular-sensitive users (prefers-reduced-motion) skip the morph
  // animation; content just switches
  if (!doc.startViewTransition || window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    await update()
    await nextTick()
    return
  }
  const transition = doc.startViewTransition(async () => {
    await update()
    // Wait for Vue to finish rendering before the browser captures the new
    // snapshot, otherwise the snapshot still holds the old DOM
    await nextTick()
  })
  // Skipped transitions (e.g. re-triggered mid-animation) reject; treat as a normal end
  await transition.finished.catch(() => {})
}
