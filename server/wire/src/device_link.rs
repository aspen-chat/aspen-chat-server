//! What a deployment and its clients agree on about signing one device in from another.

/// The longest a read of a device link waits for it to move on (`?wait=`), in seconds: well
/// under the sixty seconds a reverse proxy commonly allows a request, so a read waiting its
/// longest is not cut off on its way back. Clients ask for it whole; the deployment answers
/// sooner where its request deadline is shorter.
pub const MOST_WAIT_SECONDS: u64 = 25;
