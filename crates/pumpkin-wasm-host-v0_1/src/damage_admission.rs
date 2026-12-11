//! Optional guest export for admitting hits to registered synthetic core targets.
//!
//! The canonical `plugin` world does not require this export. A guest that
//! opted in declares the separate `plugin-with-damage-admission` world; the
//! host detects the export after instantiation and leaves legacy guests alone.

use wasmtime::Store;
use wasmtime::component::types::ComponentItem;
use wasmtime::component::{Func, Instance};

use crate::{
    PluginHostState,
    pumpkin::plugin::{damage_types::DamageType, uuid::Uuid},
};
use pumpkin_wasm_host_common::plugin::WasmPlugin;

const EXPORT: &str = "pumpkin:plugin/damage-admission@0.1.0";
const ADMIT: &str = "admit-damage";

/// The typed WIT parameter list of `admit-damage`.
type Params = (String, String, i32, Option<Uuid>, f32, DamageType);

/// A hit the host asks the guest to admit.
#[derive(Clone, Debug)]
pub struct DamageRequest {
    /// Name of the world containing the target.
    pub world_name: String,
    /// Dimension of the world containing the target.
    pub dimension: String,
    /// Runtime entity ID of the target.
    pub target_id: i32,
    /// Resolved attacking player, when the host could attribute the hit.
    pub attacker: Option<Uuid>,
    /// Damage before the host's native mob effects.
    pub damage: f32,
    /// Damage type the host attributes the hit to.
    pub damage_type: DamageType,
}

/// A loaded `admit-damage` export.
#[derive(Clone, Copy)]
pub struct DamageAdmission {
    func: Func,
}

impl DamageAdmission {
    /// Looks up the optional export on an instantiated component.
    ///
    /// A missing export is the legacy-guest case and returns `Ok(None)`. An
    /// export that is not an instance or lacks the function is ignored with a
    /// warning. A function with the wrong signature fails loading.
    pub(crate) fn detect(
        store: &mut Store<PluginHostState>,
        instance: &Instance,
    ) -> wasmtime::Result<Option<Self>> {
        let Some((item, interface)) = instance.get_export(&mut *store, None, EXPORT) else {
            return Ok(None);
        };
        if !matches!(item, ComponentItem::ComponentInstance(_)) {
            tracing::warn!(
                export = EXPORT,
                "Ignoring damage-admission export because it is not an instance"
            );
            return Ok(None);
        }

        let Some((item, function)) = instance.get_export(&mut *store, Some(&interface), ADMIT)
        else {
            tracing::warn!(
                export = EXPORT,
                function = ADMIT,
                "Ignoring damage-admission export because the function is missing"
            );
            return Ok(None);
        };
        if !matches!(item, ComponentItem::ComponentFunc(_)) {
            tracing::warn!(
                export = EXPORT,
                function = ADMIT,
                "Ignoring damage-admission export because it is not a function"
            );
            return Ok(None);
        }
        let Some(func) = instance.get_func(&mut *store, function) else {
            tracing::warn!(
                export = EXPORT,
                function = ADMIT,
                "Ignoring damage-admission export because the function could not be loaded"
            );
            return Ok(None);
        };

        func.typed::<Params, (bool,)>(&*store)?;
        Ok(Some(Self { func }))
    }
}

/// Calls the optional damage-admission export for `plugin`.
///
/// Returns `Ok(None)` when the guest did not opt in. The caller is responsible
/// for only calling this for a registered synthetic core target and for placing
/// the call after its plugin vetoes.
pub async fn call_damage_admission(
    plugin: &WasmPlugin,
    request: DamageRequest,
) -> wasmtime::Result<Option<bool>> {
    let Some(admission) = plugin.instance::<crate::Plugin>().damage_admission() else {
        return Ok(None);
    };
    let params = (
        request.world_name,
        request.dimension,
        request.target_id,
        request.attacker,
        request.damage,
        request.damage_type,
    );

    plugin
        .store
        .call_guest(move |mut guest| {
            Box::pin(async move {
                let (admitted,) = guest
                    .call_func::<Params, (bool,)>(admission.func, params)
                    .await?;
                Ok(Some(admitted))
            })
        })
        .await
}
