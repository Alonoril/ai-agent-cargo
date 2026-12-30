#[cfg(target_os = "macos")]
type Ticks = [u32; libc::CPU_STATE_MAX as usize];

pub(super) fn available_jobs(limit: usize) -> usize {
    #[cfg(target_os = "macos")]
    {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        if let Some((before, after)) = sample() {
            return jobs_from_ticks(&before, &after, cores, limit);
        }
    }
    let _ = limit;
    1
}

#[cfg(target_os = "macos")]
fn jobs_from_ticks(before: &[Ticks], after: &[Ticks], cores: usize, limit: usize) -> usize {
    if before.len() != after.len() {
        return 1;
    }
    let mut idle = 0u128;
    let mut total = 0u128;
    for (old, new) in before.iter().zip(after) {
        for (state, (&old, &new)) in old.iter().zip(new).enumerate() {
            let delta = u128::from(new.wrapping_sub(old));
            total += delta;
            if state == libc::CPU_STATE_IDLE as usize {
                idle += delta;
            }
        }
    }
    if total == 0 {
        return 1;
    }
    let jobs = (idle * cores as u128).div_ceil(total) as usize;
    jobs.clamp(1, limit)
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // libc's Mach port accessors match the macOS API.
fn sample() -> Option<(Vec<Ticks>, Vec<Ticks>)> {
    use std::{ptr, slice, thread::sleep, time::Duration};

    unsafe extern "C" {
        fn mach_port_deallocate(
            task: libc::mach_port_t,
            name: libc::mach_port_t,
        ) -> libc::kern_return_t;
    }

    fn read_ticks(host: libc::host_t) -> Option<Vec<Ticks>> {
        let mut cpus = 0;
        let mut info = ptr::null_mut();
        let mut count = 0;
        // The kernel returns one CPU_STATE_MAX-element block per logical CPU.
        let result = unsafe {
            libc::host_processor_info(
                host,
                libc::PROCESSOR_CPU_LOAD_INFO,
                &mut cpus,
                &mut info,
                &mut count,
            )
        };
        if result != 0 || info.is_null() {
            return None;
        }
        let entries = count as usize;
        let cpus = cpus as usize;
        let ticks = (cpus > 0 && entries == cpus * libc::CPU_STATE_MAX as usize).then(|| {
            // The bounds above match the kernel's allocation. Copy before freeing it.
            unsafe { slice::from_raw_parts(info.cast::<Ticks>(), cpus) }.to_vec()
        });
        unsafe {
            libc::vm_deallocate(
                libc::mach_task_self(),
                info as libc::vm_address_t,
                (entries * size_of::<libc::integer_t>()) as libc::vm_size_t,
            )
        };
        ticks
    }

    // Obtain a send right and release it on both the success and failure paths.
    let host = unsafe { libc::mach_host_self() };
    let readings = read_ticks(host).and_then(|before| {
        sleep(Duration::from_millis(150));
        read_ticks(host).map(|after| (before, after))
    });
    unsafe { mach_port_deallocate(libc::mach_task_self(), host) };
    readings
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn allocates_idle_cores_up_to_the_limit() {
        let before = &[[0, 0, 0, 0]];
        assert_eq!(jobs_from_ticks(before, &[[0, 0, 100, 0]], 20, 20), 20);
        assert_eq!(jobs_from_ticks(before, &[[0, 0, 100, 0]], 24, 20), 20);
        assert_eq!(jobs_from_ticks(before, &[[10, 30, 60, 0]], 20, 20), 12);
        assert_eq!(jobs_from_ticks(before, &[[0, 100, 0, 0]], 20, 20), 1);
        assert_eq!(jobs_from_ticks(before, before, 20, 20), 1);
        assert_eq!(jobs_from_ticks(before, &[], 20, 20), 1);
        assert_eq!(
            jobs_from_ticks(&[[0, 0, u32::MAX, 0]], &[[2, 0, 2, 0]], 20, 20),
            12
        );
    }

    #[test]
    fn macos_cpu_counters_advance() {
        let (before, after) = sample().expect("macOS CPU load counters");
        assert_ne!(before, after);
    }
}
