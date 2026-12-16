import { useCallback, useEffect, useRef, useState } from "react";
import { useClovyDataChanged } from "../../lib/clovy-data-events";
import { onActivityTimelineUpdated } from "../../lib/activity-timeline";
import {
  type DayIntelligenceDto,
  dayIntelligence,
  onDayIntelligenceUpdated,
} from "../../lib/day-intelligence";

export type DayIntelligenceState = {
  /** The read for `day`, or null while it is loading. */
  data: DayIntelligenceDto | null;
  loaded: boolean;
  error: string | null;
  /** Reads the day again. */
  reload: () => void;
  /**
   * Shows `data` (a finished generation, the newest state of the day it was
   * started for) over reads still in flight. Dropped once the view left that day.
   */
  replace: (data: DayIntelligenceDto) => void;
};

/**
 * The day's workstreams and reports for the "Today" grid, read again when
 * the backend reports new intelligence for that day or new captured
 * activity. A read for a day the view has left is dropped.
 */
export function useDayIntelligence(day: string): DayIntelligenceState {
  const [state, setState] = useState<{
    day: string;
    data: DayIntelligenceDto | null;
    loaded: boolean;
    error: string | null;
  }>({
    day,
    data: null,
    loaded: false,
    error: null,
  });
  const latest = useRef(0);
  const queued = useRef(false);
  const currentDay = useRef(day);
  currentDay.current = day;
  const loadCurrent = useRef<(privacy?: boolean) => void>(() => {});
  useClovyDataChanged("dictations", (change) => loadCurrent.current(change.deleted));

  useEffect(() => {
    let active = true;
    let inFlight = false;
    const load = async () => {
      if (!active) return;
      if (inFlight) {
        queued.current = true;
        return;
      }
      inFlight = true;
      const request = ++latest.current;
      try {
        const data = await dayIntelligence(day);
        if (active && request === latest.current) {
          setState({ day, data: data ?? null, loaded: true, error: null });
        }
      } catch (failure) {
        if (active && request === latest.current) {
          const message =
            failure && typeof failure === "object" && "message" in failure
              ? String(failure.message)
              : String(failure);
          setState((previous) => ({
            day,
            data: previous.day === day ? previous.data : null,
            loaded: true,
            error: message,
          }));
        }
      } finally {
        inFlight = false;
        if (active && queued.current) {
          queued.current = false;
          void load();
        }
      }
    };
    loadCurrent.current = (privacy) => {
      if (!active) return;
      if (privacy) {
        latest.current++;
        setState({ day, data: null, loaded: false, error: null });
      }
      void load();
    };
    void load();
    const cleanups: (() => void)[] = [];
    void onDayIntelligenceUpdated((payload) => {
      if (payload.day === day) void load();
    }).then((unlisten) => (active ? cleanups.push(unlisten) : unlisten()));
    void onActivityTimelineUpdated((privacy) => {
      if (active) loadCurrent.current(privacy);
    }).then((unlisten) => (active ? cleanups.push(unlisten) : unlisten()));
    return () => {
      active = false;
      queued.current = false;
      for (const cleanup of cleanups) cleanup();
    };
  }, [day]);

  const reload = useCallback(() => loadCurrent.current(), []);
  const replace = useCallback(
    (data: DayIntelligenceDto) => {
      if (currentDay.current !== day) return;
      latest.current++;
      queued.current = false;
      setState({ day, data, loaded: true, error: null });
    },
    [day],
  );

  return state.day === day
    ? { data: state.data, loaded: state.loaded, error: state.error, reload, replace }
    : { data: null, loaded: false, error: null, reload, replace };
}
