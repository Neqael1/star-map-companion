import { loadingLayoutForAction } from "./loading-plan.js";

function buildOverview(stages) {
  if (stages.length < 2 || !stages.every(({ action }) => action === stages[0].action)) return null;

  const action = stages[0].action;
  const targetKey = action === "pickup" ? "load" : "unload";
  const target = stages.flatMap((stage) => stage[targetKey]);
  const unpositioned = stages.flatMap((stage) => stage.unpositioned);
  const targetIds = new Set([...target, ...unpositioned].map(({ lot }) => lot.id));
  // Pickups accumulate toward the last layout, while deliveries free space from the first layout.
  const contextStage = action === "pickup" ? stages.at(-1) : stages[0];
  const remaining = (items) => items.filter(({ lot }) => !targetIds.has(lot.id));

  return {
    action,
    [targetKey]: target,
    [action === "pickup" ? "unload" : "load"]: [],
    aboard: remaining(contextStage.aboard),
    planned: remaining(contextStage.planned),
    unpositioned,
    unpositionedAboard: remaining(contextStage.unpositionedAboard),
    unpositionedPlanned: remaining(contextStage.unpositionedPlanned),
  };
}

/**
 * Build the cargo state for the inline ship view.
 *
 * Each action is its own ordered stage. A delivery stage shows its cargo in
 * `unload` and a pickup stage shows its cargo in `load`. `aboard` is the
 * planner's positioned context at that exact point in the route. Keeping
 * stages separate matters when a delivery frees cells that a later pickup
 * reuses during the same stop.
 */
export function buildCargoSceneState(plan, visits = [], { locationId = null, followGame = false } = {}) {
  const actualIds = new Set((plan?.onboard ?? [])
    .flatMap(({ loads = [] }) => loads.map(({ lot }) => lot.id)));
  const actual = (plan?.onboard ?? []).flatMap(({ id: bay, loads = [] }) => loads
    .flatMap(({ lot, placements = [] }) => placements
      .map((placement) => ({ lot, bay, placement }))));
  const actualUnpositioned = (plan?.onboard ?? []).flatMap(({ id: bay, loads = [] }) => loads
    .filter(({ placements }) => !placements?.length)
    .map(({ lot, amount }) => ({ lot, spaces: [{ bay, amount }] })));
  const candidates = visits
    .map((visit, visitIndex) => ({ visit, visitIndex }))
    .filter(({ visit }) => visit.actions?.length);

  const selected = candidates[0];
  if (!selected) return {
    visit: null,
    visitIndex: null,
    reached: false,
    stages: [],
    overview: null,
    aboard: actual,
    unpositionedAboard: actualUnpositioned,
  };

  const { visit, visitIndex } = selected;
  const stages = visit.actions.map((action) => {
    const layout = loadingLayoutForAction(plan, action);
    const targetKey = action.action === "pickup" ? "load" : "unload";
    const aboard = layout.context.filter(({ lot }) => actualIds.has(lot.id));
    const planned = layout.context.filter(({ lot }) => !actualIds.has(lot.id));
    const unpositionedAboard = layout.unpositionedContext.filter(({ lot }) => actualIds.has(lot.id));
    const unpositionedPlanned = layout.unpositionedContext.filter(({ lot }) => !actualIds.has(lot.id));
    return {
      action: action.action,
      mission: action.mission,
      location: action.location,
      load: targetKey === "load" ? layout.target : [],
      unload: targetKey === "unload" ? layout.target : [],
      aboard,
      planned,
      unpositioned: layout.unpositioned,
      unpositionedAboard,
      unpositionedPlanned,
    };
  });

  return {
    visit,
    visitIndex,
    reached: Boolean(followGame && locationId != null && visit.location === locationId),
    stages,
    overview: buildOverview(stages),
    aboard: actual,
    unpositionedAboard: actualUnpositioned,
  };
}
