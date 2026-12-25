// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Simulated thermal plant (the simulator's heater + block + sensor).
//!
//! Lumped two-node model: the heater block (heat capacity `capacity`,
//! heated by `power * u`, losing `loss * (1 + fan_loss * f)` W/K to
//! ambient) and the sensor, a first-order lag of `sensor_tau` behind the
//! block (or behind ambient when detached). Optionally the block also heats
//! a mass around it (`soak_*`) and its loss grows with the temperature
//! (`loss_rise`). Integrated with sub-steps of
//! at most 10 ms (explicit Euler, stable: every time constant >= 0.5 s).

/// Plant parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlantParams {
    /// Heater power at full duty, W.
    pub power: f64,
    /// Heat capacity, J/K.
    pub capacity: f64,
    /// Loss to ambient, W/K.
    pub loss: f64,
    /// Extra loss at full fan, fraction of `loss`.
    pub fan_loss: f64,
    /// Sensor lag time constant, s.
    pub sensor_tau: f64,
    /// Ambient, °C.
    pub ambient: f64,
    /// Metal around the block that soaks up its heat (heat break, a bed's
    /// frame): heat capacity, J/K (0: none), ...
    pub soak_capacity: f64,
    /// ... and conductance to the block, W/K.
    pub soak_conductance: f64,
    /// Growth of the loss with the temperature (radiation, convection),
    /// as a fraction of `loss` per °C above ambient.
    pub loss_rise: f64,
}

impl PlantParams {
    /// A 40 W cartridge in an aluminium block (~15 J/K), 0.067 W/K loss
    /// (≈ 30 % duty at 200 °C), part fan adds 50 % loss, 2 s sensor lag.
    pub fn hotend() -> Self {
        Self {
            power: 40.0,
            capacity: 15.0,
            loss: 0.067,
            fan_loss: 0.5,
            sensor_tau: 2.0,
            ambient: 22.0,
            soak_capacity: 0.0,
            soak_conductance: 0.0,
            loss_rise: 0.0,
        }
    }

    /// A small, fast 50 W hotend: 9.8 °C/s at full duty (5 J/K), a loss of
    /// 0.032 W/K (8 % duty at 150 °C) that a strong part fan more than
    /// doubles, and a heat break that takes more heat than that for the
    /// first minutes (3 J/K behind 0.05 W/K).
    pub fn fast_hotend() -> Self {
        Self {
            power: 50.0,
            capacity: 5.0,
            loss: 0.032,
            fan_loss: 1.1,
            sensor_tau: 1.0,
            ambient: 23.0,
            soak_capacity: 3.0,
            soak_conductance: 0.05,
            loss_rise: 0.0,
        }
    }

    /// A 220 W 235 x 235 mm bed (~800 J/K), 1.2 W/K loss, 5 s sensor lag.
    pub fn bed() -> Self {
        Self {
            power: 220.0,
            capacity: 800.0,
            loss: 1.2,
            fan_loss: 0.05,
            sensor_tau: 5.0,
            ambient: 22.0,
            soak_capacity: 0.0,
            soak_conductance: 0.0,
            loss_rise: 0.0,
        }
    }

    /// Steady-state rise at full power, fan off, °C.
    pub fn gain(&self) -> f64 {
        self.power / self.loss
    }

    /// Block time constant, s.
    pub fn time_constant(&self) -> f64 {
        self.capacity / self.loss
    }
}

/// Plant state.
#[derive(Debug, Clone, PartialEq)]
pub struct Plant {
    /// Parameters.
    pub p: PlantParams,
    /// Block temperature, °C.
    pub block: f64,
    /// Sensor temperature, °C.
    pub sensor: f64,
    /// Temperature of the metal that soaks up heat, °C.
    pub soak: f64,
    /// Sensor fell off the block: it follows ambient instead.
    pub detached: bool,
}

impl Plant {
    /// At ambient.
    pub fn new(p: PlantParams) -> Self {
        Self {
            p,
            block: p.ambient,
            sensor: p.ambient,
            soak: p.ambient,
            detached: false,
        }
    }

    /// Advance `dt` s with heater duty `u` (0..1) and fan `f` (0..1).
    pub fn step(&mut self, dt: f64, u: f64, f: f64) {
        let mut left = dt.max(0.0);
        while left > 0.0 {
            let h = left.min(0.01);
            let p = &self.p;
            let rise = self.block - p.ambient;
            let mut q = p.power * u.clamp(0.0, 1.0)
                - p.loss
                    * (1.0 + p.loss_rise * rise)
                    * (1.0 + p.fan_loss * f.clamp(0.0, 1.0))
                    * rise;
            if p.soak_capacity > 0.0 {
                let into = p.soak_conductance * (self.block - self.soak);
                self.soak += h * into / p.soak_capacity;
                q -= into;
            }
            self.block += h * q / p.capacity;
            let to = if self.detached { p.ambient } else { self.block };
            self.sensor += h * (to - self.sensor) / p.sensor_tau.max(0.01);
            left -= h;
        }
    }
}
