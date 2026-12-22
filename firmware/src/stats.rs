//! What only the board can measure: memory, stacks and processor load. All of it is read-only ESP-IDF calls.
#![expect(
    unsafe_code,
    reason = "ESP-IDF's counters have no safe wrapper; every call only reads"
)]

use esp_idf_svc::sys;

/// Free memory now, the lowest since start, and the largest block.
pub(crate) fn heap() -> [u32; 3] {
    // SAFETY: these functions take no pointers and only read the allocator's counters.
    let (free, lowest, largest) = unsafe {
        (
            sys::esp_get_free_heap_size(),
            sys::esp_get_minimum_free_heap_size(),
            sys::heap_caps_get_largest_free_block(sys::MALLOC_CAP_8BIT),
        )
    };
    [free, lowest, u32::try_from(largest).unwrap_or(u32::MAX)]
}

/// The calling task, to ask about later.
pub(crate) fn current_task() -> usize {
    // SAFETY: returns the handle of the running task.
    let task = unsafe { sys::xTaskGetCurrentTaskHandle() };
    task.addr()
}

/// Bytes of stack a task never used. `task` must be a task that never ends (0: unknown).
pub(crate) fn stack_free(task: usize) -> u32 {
    if task == 0 {
        return 0;
    }
    // SAFETY: the handle came from `current_task` in a task that runs for the life of the program.
    unsafe { sys::uxTaskGetStackHighWaterMark(std::ptr::without_provenance_mut::<sys::tskTaskControlBlock>(task)) }
}

/// Stack the MQTT client's task never used.
pub(crate) fn mqtt_stack_free() -> u32 {
    // SAFETY: looks a task up by its name; the name is a constant C string.
    let task = unsafe { sys::xTaskGetHandle(c"mqtt_task".as_ptr()) };
    if task.is_null() {
        return 0;
    }
    // SAFETY: the handle was just found; the MQTT task ends only when its client is dropped, on this same thread.
    unsafe { sys::uxTaskGetStackHighWaterMark(task) }
}

/// Processor load of each core between two calls, from the idle tasks' run time.
#[derive(Default)]
pub(crate) struct Load {
    idle: [u32; 2],
    at_us: u32,
    percent: [f32; 2],
}

impl Load {
    pub(crate) fn sample(&mut self) -> [f32; 2] {
        // SAFETY: reads the system timer.
        let now = unsafe { sys::esp_timer_get_time() };
        // the run-time counters are microseconds in 32 bits, which wrap: so does this
        let now = u32::try_from(now % (1 << 32)).unwrap_or(0);
        let elapsed = now.wrapping_sub(self.at_us);
        if elapsed < 1_000_000 {
            return self.percent;
        }
        for (core, (idle, percent)) in self.idle.iter_mut().zip(&mut self.percent).enumerate() {
            // SAFETY: the core number is 0 or 1.
            let total = unsafe { sys::ulTaskGetIdleRunTimeCounterForCore(i32::try_from(core).unwrap_or(0)) };
            let spent = total.wrapping_sub(*idle);
            *idle = total;
            // thousandths, so no precision is lost on the way
            let idle = u64::from(spent) * 1000 / u64::from(elapsed);
            let busy = 1000_u64.saturating_sub(idle);
            *percent = f32::from(u16::try_from(busy).unwrap_or(1000)) / 10.0;
        }
        self.at_us = now;
        self.percent
    }
}
