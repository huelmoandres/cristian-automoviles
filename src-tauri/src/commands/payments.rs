use std::collections::HashSet;

use chrono::NaiveDate;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use tauri::State;
use ts_rs::TS;

use super::{clean, fmt_date, non_negative, parse_date, scalar};
use crate::commands::plans::MAX_INSTALLMENTS;
use crate::commands::sales::{self, SaleDetail};
use crate::domain::finance;
use crate::domain::status::{Currency, PaymentMethod, SaleStatus};
use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// Requires the installment table to use the alias `i`.
pub(crate) const HAS_LATE_PAYMENT_SQL: &str = "EXISTS (SELECT 1 FROM payments previous_payment
     WHERE previous_payment.installment_id = i.id
       AND previous_payment.late_fee_assessed = 1)
     AS has_late_payment";

const MAX_SAFE_CENTS: i64 = 9_007_199_254_740_991;

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Payment {
    pub id: i64,
    pub sale_id: i64,
    pub installment_id: i64,
    pub installment_number: i64,
    pub paid_at: String,
    pub amount_cents: i64,
    pub late_fee_cents: i64,
    pub method: PaymentMethod,
    pub notes: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PaymentPreview {
    pub installment_id: i64,
    pub sale_id: i64,
    pub number: i64,
    pub due_date: String,
    pub amount_cents: i64,
    pub paid_amount_cents: i64,
    pub remaining_cents: i64,
    pub currency: Currency,
    pub is_late: bool,
    pub days_late: i64,
    pub late_fee_bp: i64,
    pub grace_days: i64,
    pub suggested_late_fee_cents: i64,
}

#[derive(Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PaymentInput {
    pub installment_id: i64,
    pub paid_at: String,
    /// Principal to collect; `null` pays the remaining principal in full.
    pub amount_cents: Option<i64>,
    /// Recargo a cobrar: por defecto el sugerido, editable para condonar o ajustar.
    pub late_fee_cents: i64,
    pub method: PaymentMethod,
    pub notes: Option<String>,
}

fn map_row(row: &Row) -> rusqlite::Result<Payment> {
    Ok(Payment {
        id: row.get("id")?,
        sale_id: row.get("sale_id")?,
        installment_id: row.get("installment_id")?,
        installment_number: row.get("installment_number")?,
        paid_at: row.get("paid_at")?,
        amount_cents: row.get("amount_cents")?,
        late_fee_cents: row.get("late_fee_cents")?,
        method: row.get("method")?,
        notes: row.get("notes")?,
        created_at: row.get("created_at")?,
    })
}

pub fn list_for_sale(conn: &Connection, sale_id: i64) -> AppResult<Vec<Payment>> {
    let mut stmt = conn.prepare(
        "SELECT p.*, i.number AS installment_number
         FROM payments p JOIN installments i ON i.id = p.installment_id
         WHERE p.sale_id = ?1 ORDER BY p.paid_at DESC, p.id DESC",
    )?;
    let rows = stmt.query_map([sale_id], map_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

struct InstallmentInfo {
    sale_id: i64,
    number: i64,
    due_date: String,
    amount_cents: i64,
    paid_amount_cents: i64,
    late_fee_cents: i64,
    has_late_payment: bool,
    paid: bool,
    sale_status: SaleStatus,
    currency: Currency,
    late_fee_bp: i64,
    grace_days: i64,
}

fn installment_info(conn: &Connection, installment_id: i64) -> AppResult<InstallmentInfo> {
    conn.query_row(
        &format!(
            "SELECT i.sale_id, i.number, i.due_date, i.amount_cents, i.paid_at IS NOT NULL,
                s.status, s.currency, s.late_fee_bp, s.grace_days, i.paid_amount_cents,
                i.late_fee_cents, {HAS_LATE_PAYMENT_SQL}
         FROM installments i JOIN sales s ON s.id = i.sale_id
         WHERE i.id = ?1"
        ),
        [installment_id],
        |r| {
            Ok(InstallmentInfo {
                sale_id: r.get(0)?,
                number: r.get(1)?,
                due_date: r.get(2)?,
                amount_cents: r.get(3)?,
                paid: r.get(4)?,
                sale_status: r.get(5)?,
                currency: r.get(6)?,
                late_fee_bp: r.get(7)?,
                grace_days: r.get(8)?,
                paid_amount_cents: r.get(9)?,
                late_fee_cents: r.get(10)?,
                has_late_payment: r.get("has_late_payment")?,
            })
        },
    )
    .optional()?
    .ok_or(AppError::NotFound("Cuota"))
}

pub fn preview(conn: &Connection, installment_id: i64, paid_at: &str) -> AppResult<PaymentPreview> {
    let info = installment_info(conn, installment_id)?;
    let pay_date = parse_date(paid_at, "Fecha de pago")?;
    preview_installment(installment_id, info, pay_date)
}

fn preview_installment(
    installment_id: i64,
    info: InstallmentInfo,
    pay_date: NaiveDate,
) -> AppResult<PaymentPreview> {
    let due = parse_date(&info.due_date, "Vencimiento")?;
    Ok(PaymentPreview {
        installment_id,
        sale_id: info.sale_id,
        number: info.number,
        amount_cents: info.amount_cents,
        paid_amount_cents: info.paid_amount_cents,
        remaining_cents: (info.amount_cents - info.paid_amount_cents).max(0),
        currency: info.currency,
        is_late: finance::is_late(due, pay_date, info.grace_days),
        days_late: finance::days_late(due, pay_date),
        late_fee_bp: info.late_fee_bp,
        grace_days: info.grace_days,
        suggested_late_fee_cents: if info.has_late_payment {
            0
        } else {
            finance::late_fee(
                info.amount_cents,
                info.late_fee_bp,
                due,
                pay_date,
                info.grace_days,
            )
        },
        due_date: info.due_date,
    })
}

fn selected_installments(
    conn: &Connection,
    installment_ids: &[i64],
) -> AppResult<Vec<InstallmentInfo>> {
    if installment_ids.is_empty() || installment_ids.len() > MAX_INSTALLMENTS as usize {
        return Err(AppError::validation(format!(
            "Seleccioná entre 1 y {MAX_INSTALLMENTS} cuotas"
        )));
    }
    let mut seen = HashSet::new();
    let mut sale_id = None;
    installment_ids
        .iter()
        .map(|id| {
            if !seen.insert(*id) {
                return Err(AppError::validation(
                    "No se puede cobrar una cuota dos veces",
                ));
            }
            let info = installment_info(conn, *id)?;
            if sale_id.is_some_and(|sale_id| sale_id != info.sale_id) {
                return Err(AppError::validation(
                    "Las cuotas deben ser de la misma venta",
                ));
            }
            sale_id = Some(info.sale_id);
            if info.sale_status == SaleStatus::Cancelled {
                return Err(AppError::validation("La venta está anulada"));
            }
            if info.paid {
                return Err(AppError::validation("La cuota ya está paga"));
            }
            if info.sale_status != SaleStatus::Active {
                return Err(AppError::validation("La venta no tiene cuotas pendientes"));
            }
            Ok(info)
        })
        .collect()
}

pub fn preview_many(
    conn: &Connection,
    installment_ids: &[i64],
    paid_at: &str,
) -> AppResult<Vec<PaymentPreview>> {
    let pay_date = parse_date(paid_at, "Fecha de pago")?;
    let infos = selected_installments(conn, installment_ids)?;
    installment_ids
        .iter()
        .zip(infos)
        .map(|(id, info)| preview_installment(*id, info, pay_date))
        .collect()
}

/// Registers partial or full payments atomically, preserving each history entry.
pub fn register_many(conn: &mut Connection, inputs: Vec<PaymentInput>) -> AppResult<SaleDetail> {
    let tx = conn.transaction()?;
    let ids: Vec<_> = inputs.iter().map(|input| input.installment_id).collect();
    let infos = selected_installments(&tx, &ids)?;
    let sale_id = infos[0].sale_id;
    let prepared = inputs
        .into_iter()
        .zip(infos)
        .map(|(input, info)| {
            let pay_date = parse_date(&input.paid_at, "Fecha de pago")?;
            let paid_at = fmt_date(pay_date);
            let late_fee_cents = non_negative(input.late_fee_cents, "El recargo")?;
            let remaining = info.amount_cents - info.paid_amount_cents;
            let amount_cents = input.amount_cents.unwrap_or(remaining);
            if amount_cents <= 0 || amount_cents > remaining {
                return Err(AppError::validation(
                    "El importe debe ser mayor a cero y no superar el saldo de la cuota",
                ));
            }
            if amount_cents > MAX_SAFE_CENTS
                || info
                    .late_fee_cents
                    .checked_add(late_fee_cents)
                    .is_none_or(|total| total > MAX_SAFE_CENTS)
            {
                return Err(AppError::validation("El importe es demasiado grande"));
            }
            let due = parse_date(&info.due_date, "Vencimiento")?;
            let late_fee_assessed = late_fee_cents > 0
                || (!info.has_late_payment && finance::is_late(due, pay_date, info.grace_days));
            Ok((
                input,
                amount_cents,
                paid_at,
                late_fee_cents,
                late_fee_assessed,
            ))
        })
        .collect::<AppResult<Vec<_>>>()?;

    for (input, amount_cents, paid_at, late_fee_cents, late_fee_assessed) in prepared {
        tx.execute(
            "INSERT INTO payments (sale_id, installment_id, paid_at, amount_cents, late_fee_cents,
                method, notes, late_fee_assessed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                sale_id,
                input.installment_id,
                paid_at,
                amount_cents,
                late_fee_cents,
                input.method,
                clean(input.notes),
                late_fee_assessed
            ],
        )?;
        refresh_installment(&tx, input.installment_id)?;
    }
    refresh_sale_status(&tx, sale_id)?;
    tx.commit()?;
    sales::detail(conn, sale_id)
}

pub fn register(conn: &mut Connection, input: PaymentInput) -> AppResult<SaleDetail> {
    register_many(conn, vec![input])
}

fn refresh_installment(conn: &Connection, installment_id: i64) -> AppResult<()> {
    let (amount_cents, paid_cents, late_fee_cents, latest_payment): (
        i64,
        i64,
        i64,
        Option<String>,
    ) = conn.query_row(
        "SELECT i.amount_cents, COALESCE(SUM(p.amount_cents), 0),
                    COALESCE(SUM(p.late_fee_cents), 0), MAX(p.paid_at)
             FROM installments i LEFT JOIN payments p ON p.installment_id = i.id
             WHERE i.id = ?1 GROUP BY i.id",
        [installment_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let paid_at = if paid_cents >= amount_cents {
        latest_payment
    } else {
        None
    };
    conn.execute(
        "UPDATE installments SET paid_at = ?1, paid_amount_cents = ?2, late_fee_cents = ?3
         WHERE id = ?4",
        params![paid_at, paid_cents, late_fee_cents, installment_id],
    )?;
    Ok(())
}

fn refresh_sale_status(conn: &Connection, sale_id: i64) -> AppResult<()> {
    let unpaid = scalar(
        conn,
        "SELECT COUNT(*) FROM installments WHERE sale_id = ?1 AND paid_amount_cents < amount_cents",
        [sale_id],
    )?;
    conn.execute(
        "UPDATE sales SET status = ?1 WHERE id = ?2 AND status != ?3",
        params![
            if unpaid == 0 {
                SaleStatus::Paid
            } else {
                SaleStatus::Active
            },
            sale_id,
            SaleStatus::Cancelled
        ],
    )?;
    Ok(())
}

/// Removes one payment and recomputes the installment from its remaining history.
pub fn delete(conn: &mut Connection, payment_id: i64) -> AppResult<SaleDetail> {
    let (sale_id, installment_id): (i64, i64) = conn
        .query_row(
            "SELECT sale_id, installment_id FROM payments WHERE id = ?1",
            [payment_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(AppError::NotFound("Pago"))?;
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM payments WHERE id = ?1", [payment_id])?;
    refresh_installment(&tx, installment_id)?;
    refresh_sale_status(&tx, sale_id)?;
    tx.commit()?;
    sales::detail(conn, sale_id)
}

#[tauri::command(async)]
pub fn preview_payment(
    state: State<'_, AppState>,
    installment_id: i64,
    paid_at: String,
) -> AppResult<PaymentPreview> {
    preview(&*state.authed()?, installment_id, &paid_at)
}

#[tauri::command(async)]
pub fn register_payment(state: State<'_, AppState>, input: PaymentInput) -> AppResult<SaleDetail> {
    register(&mut *state.authed()?, input)
}

#[tauri::command(async)]
pub fn preview_payments(
    state: State<'_, AppState>,
    installment_ids: Vec<i64>,
    paid_at: String,
) -> AppResult<Vec<PaymentPreview>> {
    preview_many(&*state.authed()?, &installment_ids, &paid_at)
}

#[tauri::command(async)]
pub fn register_payments(
    state: State<'_, AppState>,
    input: Vec<PaymentInput>,
) -> AppResult<SaleDetail> {
    register_many(&mut *state.authed()?, input)
}

#[tauri::command(async)]
pub fn delete_payment(state: State<'_, AppState>, id: i64) -> AppResult<SaleDetail> {
    delete(&mut *state.authed()?, id)
}
