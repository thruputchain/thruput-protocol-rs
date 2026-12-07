//! Signature pins for `thruput_operator` (generated: src/operator.rs).

use thruput_operator::{
    Operator_Operator1, Operator_Operator1_Client, OperatorStatus,
};
use thruput_rpc_api::{ProgramError, RpcError};
use xdrs::EncodesAs;

pub mod operator {
    use super::*;
    type S = Operator_Operator1_Client;

    pub async fn client_operator_null(c: &S) -> Result<(), RpcError> {
        c.operator_null().await
    }
    pub async fn client_operator_status(
        c: &S,
    ) -> Result<OperatorStatus, RpcError> {
        c.operator_status().await
    }

    pub async fn trait_operator_null<T: Operator_Operator1>(
        t: &T,
    ) -> Result<impl EncodesAs<()>, ProgramError> {
        t.operator_null().await
    }
    pub async fn trait_operator_status<T: Operator_Operator1>(
        t: &T,
    ) -> Result<impl EncodesAs<OperatorStatus>, ProgramError> {
        t.operator_status().await
    }
}
