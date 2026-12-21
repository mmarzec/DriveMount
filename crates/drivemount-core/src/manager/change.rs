// SPDX-License-Identifier: GPL-3.0-or-later

//! What Save and Delete do to the file and to the secrets (spec §6.2, FR-PROF-04, FR-PROF-07,
//! FR-PROF-08, FR-RAM-11). Everything here blocks, so it runs off the async worker threads.
//!
//! Secrets are deleted before the file changes. If the file then cannot be written, the worst that
//! has happened is a question at the next mount, and trying again works. The other way round, a
//! profile could be gone from the file with its secrets left where nothing would ever find them.

use drivemount_vfs::{Secret, SecretSlot};
use tracing::warn;
use uuid::Uuid;

use super::{ProfileChangeError, Shared};
use crate::config::UnreadableProfile;
use crate::profile::{
    JumpAuth, Profile, Protocol, SftpAuth, SmbAuth, Surroundings, probe_image_dir, read_key_head,
    validate_profile,
};

/// What FR-PROF-08 locks while a profile is in use. `cache_ttl_secs` and `keepalive_secs` are in the
/// protocol too: the drive took them when it started, so changing them could only mislead. So are a
/// RAM disk's size, persistence, image folder and *Show as network drive*, which therefore apply at
/// the next mount (FR-RAM-11).
fn connection_changed(old: &Profile, new: &Profile) -> bool {
    old.protocol != new.protocol || old.drive != new.drive || old.read_only != new.read_only
}

/// The secrets this profile says it has. Nothing else may stay in the store (spec §6.2), and *Ask
/// each time* never has any (FR-SSH-05), nor has *Current Windows user* (FR-SMB-02), nor NFS, whose
/// AUTH_SYS has no secret, nor a RAM disk.
fn may_keep(profile: &Profile, slot: SecretSlot) -> bool {
    match (&profile.protocol, slot) {
        (Protocol::Sftp(sftp), SecretSlot::Password) => {
            matches!(sftp.auth, SftpAuth::Password { remember: true })
        }
        (Protocol::Sftp(sftp), SecretSlot::Passphrase) => {
            matches!(sftp.auth, SftpAuth::KeyFile { remember: true, .. })
        }
        (Protocol::Smb(smb), SecretSlot::Password) => {
            smb.auth == SmbAuth::Password { remember: true }
        }
        (_, SecretSlot::JumpPassword) => jump_uses_a_password(profile),
        (Protocol::Smb(_), SecretSlot::Passphrase) | (Protocol::Nfs(_) | Protocol::Ram(_), _) => {
            false
        }
    }
}

fn jump_uses_a_password(profile: &Profile) -> bool {
    match &profile.protocol {
        Protocol::Sftp(sftp) => matches!(
            sftp.jump.as_ref().map(|jump| &jump.auth),
            Some(JumpAuth::Password)
        ),
        Protocol::Smb(_) | Protocol::Nfs(_) | Protocol::Ram(_) => false,
    }
}

/// The passphrase of another key file is of no use, and a wrong one is E-AUTH with no second prompt.
fn key_file_changed(old: &Profile, new: &Profile) -> bool {
    let (Protocol::Sftp(old), Protocol::Sftp(new)) = (&old.protocol, &new.protocol) else {
        return false;
    };
    matches!(
        (&old.auth, &new.auth),
        (SftpAuth::KeyFile { path: from, .. }, SftpAuth::KeyFile { path: to, .. }) if from != to
    )
}

/// The Save command. `locked` is whether the profile is in use (FR-PROF-08).
pub(super) fn save(
    shared: &Shared,
    profile: &Profile,
    secrets: &[(SecretSlot, Secret<String>)],
    locked: bool,
) -> Result<(), ProfileChangeError> {
    let mut store = shared.store.blocking_lock();
    if let Some(reason) = store.read_only() {
        return Err(ProfileChangeError::ReadOnly(reason.clone()));
    }
    let mut config = store.config().clone();
    let position = config.profiles.iter().position(|p| p.id == profile.id);
    let old = position.map(|position| &config.profiles[position]);
    if locked && old.is_some_and(|old| connection_changed(old, profile)) {
        return Err(ProfileChangeError::ConnectionFieldsLocked);
    }
    // A RAM disk may not shrink below what its image holds, which is where the saved profile says.
    let image_used = old
        .filter(|old| matches!(old.protocol, Protocol::Ram(_)))
        .and_then(|old| shared.ram.image_used(old));
    let held_letters = shared.allocator.held();
    let surroundings = Surroundings {
        read_key: &read_key_head,
        probe_folder: &probe_image_dir,
        physical_memory: shared.ram.physical_memory(),
        image_used,
        held_letters: &held_letters,
    };
    let validation = validate_profile(profile, &config.profiles, &surroundings);
    if !validation.errors.is_empty() {
        return Err(ProfileChangeError::Invalid(validation.errors));
    }

    for slot in SecretSlot::ALL {
        let outdated =
            slot == SecretSlot::Passphrase && old.is_some_and(|old| key_file_changed(old, profile));
        if outdated || !may_keep(profile, slot) {
            shared
                .secrets
                .delete(profile.id, slot)
                .map_err(ProfileChangeError::DeletingSecrets)?;
        }
    }

    // The image goes first, so the file never names a folder the image is not in (FR-RAM-11).
    let old = old.cloned();
    if let Some(old) = &old {
        shared
            .ram
            .move_image(old, profile)
            .map_err(ProfileChangeError::MovingImage)?;
    }
    match position {
        Some(position) => config.profiles[position] = profile.clone(),
        None => config.profiles.push(profile.clone()),
    }
    if let Err(error) = store.save(&config) {
        if let Some(old) = &old
            && let Err(back) = shared.ram.move_image(profile, old)
        {
            tracing::error!(id = %profile.id, error = %back, "the RAM disk's image could not be moved back");
        }
        return Err(ProfileChangeError::Save(error));
    }

    for (slot, secret) in secrets {
        if may_keep(profile, *slot) {
            shared
                .secrets
                .store(profile.id, *slot, secret)
                .map_err(ProfileChangeError::StoringSecret)?;
        }
    }
    Ok(())
}

/// The Delete command, once the profile is no longer in use (FR-PROF-07).
pub(super) fn delete(shared: &Shared, id: Uuid) -> Result<(), ProfileChangeError> {
    let mut store = shared.store.blocking_lock();
    if let Some(reason) = store.read_only() {
        return Err(ProfileChangeError::ReadOnly(reason.clone()));
    }
    // The images first: a file that is in use is the likelier failure, and it then costs nothing.
    if let Some(profile) = store.config().profiles.iter().find(|p| p.id == id) {
        shared
            .ram
            .delete_images(profile)
            .map_err(ProfileChangeError::DeletingImage)?;
    }
    shared
        .secrets
        .delete_all(id)
        .map_err(ProfileChangeError::DeletingSecrets)?;
    let mut config = store.config().clone();
    config.profiles.retain(|profile| profile.id != id);
    store.save(&config).map_err(ProfileChangeError::Save)
}

/// Takes one unreadable entry out of the file, with its secrets if the secrets are only its own: a
/// second use of an id must not cost the profile that has it its secrets.
pub(super) fn delete_unreadable(
    shared: &Shared,
    entry: &UnreadableProfile,
) -> Result<(), ProfileChangeError> {
    let mut store = shared.store.blocking_lock();
    if let Some(reason) = store.read_only() {
        return Err(ProfileChangeError::ReadOnly(reason.clone()));
    }
    let mut config = store.config().clone();
    let position = config
        .unreadable
        .iter()
        .position(|listed| listed == entry)
        .ok_or(ProfileChangeError::UnknownProfile)?;
    config.unreadable.remove(position);
    if let Some(id) = entry.id
        && !config.profiles.iter().any(|profile| profile.id == id)
        && !config.unreadable.iter().any(|other| other.id == Some(id))
    {
        shared
            .secrets
            .delete_all(id)
            .map_err(ProfileChangeError::DeletingSecrets)?;
    }
    store.save(&config).map_err(ProfileChangeError::Save)
}

/// Stores what the user asked the backend to remember, and marks the profile, so the dialog shows
/// *Remember* ticked and the next Save keeps the secret. A failure costs a question at the next mount
/// and no more, so it goes to the log: the drive is up by now.
pub(super) fn keep_remembered(
    shared: &Shared,
    id: Uuid,
    remembered: &[(SecretSlot, Secret<String>)],
) {
    let mut store = shared.store.blocking_lock();
    let mut config = store.config().clone();
    let Some(profile) = config.profiles.iter_mut().find(|p| p.id == id) else {
        return;
    };
    for (slot, secret) in remembered {
        if !has_use_for(profile, *slot) {
            warn!(%id, ?slot, "a secret this profile has no use for was not stored");
            continue;
        }
        if let Err(error) = shared.secrets.store(id, *slot, secret) {
            warn!(%id, ?slot, %error, "could not remember a secret");
            continue;
        }
        tick_remember(profile, *slot);
    }
    if *store.config() != config
        && store.read_only().is_none()
        && let Err(error) = store.save(&config)
    {
        warn!(%id, %error, "could not mark the profile as remembering its secret");
    }
}

/// Whether a backend can have had a reason to remember this: `remember` may still be off, as the user
/// has only now ticked it in the prompt.
fn has_use_for(profile: &Profile, slot: SecretSlot) -> bool {
    match (&profile.protocol, slot) {
        (Protocol::Sftp(sftp), SecretSlot::Password) => {
            matches!(sftp.auth, SftpAuth::Password { .. })
        }
        (Protocol::Sftp(sftp), SecretSlot::Passphrase) => {
            matches!(sftp.auth, SftpAuth::KeyFile { .. })
        }
        (Protocol::Smb(smb), SecretSlot::Password) => matches!(smb.auth, SmbAuth::Password { .. }),
        (_, SecretSlot::JumpPassword) => jump_uses_a_password(profile),
        (Protocol::Smb(_), SecretSlot::Passphrase) | (Protocol::Nfs(_) | Protocol::Ram(_), _) => {
            false
        }
    }
}

/// A jump host has no flag: whether its password is stored is all there is.
const fn tick_remember(profile: &mut Profile, slot: SecretSlot) {
    match &mut profile.protocol {
        Protocol::Sftp(sftp) => {
            if let (SecretSlot::Password, SftpAuth::Password { remember })
            | (SecretSlot::Passphrase, SftpAuth::KeyFile { remember, .. }) =
                (slot, &mut sftp.auth)
            {
                *remember = true;
            }
        }
        Protocol::Smb(smb) => {
            if let (SecretSlot::Password, SmbAuth::Password { remember }) = (slot, &mut smb.auth) {
                *remember = true;
            }
        }
        Protocol::Nfs(_) | Protocol::Ram(_) => {}
    }
}
