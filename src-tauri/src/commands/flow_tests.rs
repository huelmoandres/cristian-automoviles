//! Flujo completo contra una base SQLite en memoria.

use chrono::Days;

use super::clients::{self, ClientInput};
use super::payments::{self, PaymentInput};
use super::sales::{self, SaleInput};
use super::vehicles::{self, VehicleInput};
use super::{dashboard, fmt_date, plans, today};
use crate::db;
use crate::domain::finance::InstallmentStatus;
use crate::domain::status::{Currency, PaymentMethod, SaleStatus, VehicleCondition, VehicleStatus};
use crate::media::tests::temp_store;

/// Monto en pesos → centavos.
fn pesos(amount: i64) -> i64 {
    amount * 100
}

fn vehicle_input() -> VehicleInput {
    VehicleInput {
        brand: "Toyota".into(),
        model: "Corolla".into(),
        version: Some("XEi".into()),
        year: 2020,
        plate: Some("ab 123 cd".into()),
        vin: None,
        engine_number: None,
        color: Some("Gris".into()),
        km: 45_000,
        fuel: Some("Nafta".into()),
        transmission: Some("Manual".into()),
        condition: VehicleCondition::Used,
        purchase_price_cents: None,
        purchase_currency: None,
        sale_price_cents: pesos(1_000_000),
        currency: Currency::Uyu,
        status: VehicleStatus::Available,
        notes: None,
        cover_image: None,
    }
}

fn client_input(doc: &str) -> ClientInput {
    ClientInput {
        first_name: "Juan".into(),
        last_name: "Pérez".into(),
        document_type: "DNI".into(),
        document_number: doc.into(),
        phone: Some("1155555555".into()),
        email: None,
        address: None,
        city: None,
        notes: None,
    }
}

fn custom_sale_input(conn: &rusqlite::Connection, document: &str) -> SaleInput {
    let mut vehicle = vehicle_input();
    vehicle.plate = None;
    let vehicle = vehicles::create(conn, &temp_store(), vehicle).unwrap();
    let client = clients::create(conn, client_input(document)).unwrap();
    SaleInput {
        client_id: client.id,
        vehicle_id: vehicle.id,
        sale_date: fmt_date(today()),
        currency: Currency::Usd,
        price_cents: pesos(10_001),
        down_payment_cents: pesos(1_000),
        plan_id: None,
        installments_count: Some(7),
        surcharge_bp: Some(1250),
        first_due_date: Some(fmt_date(today().checked_add_days(Days::new(30)).unwrap())),
        late_fee_bp: Some(2000),
        notes: None,
    }
}

fn payment_input(installment_id: i64, paid_at: &str) -> PaymentInput {
    PaymentInput {
        installment_id,
        paid_at: paid_at.into(),
        amount_cents: None,
        late_fee_cents: 0,
        method: PaymentMethod::Transfer,
        notes: Some("Adelanto de cuotas".into()),
    }
}

#[test]
fn custom_financing_does_not_require_saved_plans() {
    let mut conn = db::open_in_memory().unwrap();
    conn.execute("DELETE FROM financing_plans", []).unwrap();
    let input = custom_sale_input(&conn, "custom-1");
    let preview = sales::preview(&conn, &input).unwrap();
    assert_eq!(preview.schedule.len(), 7);
    assert_eq!(preview.financed_cents, pesos(9_001));
    assert_eq!(preview.surcharge_bp, 1250);
    assert_eq!(preview.total_financed_cents, 1_012_613);
    assert_eq!(
        preview
            .schedule
            .iter()
            .map(|row| row.amount_cents)
            .sum::<i64>(),
        preview.total_financed_cents
    );
    assert!(preview.schedule.iter().all(|row| row.amount_cents > 0));

    let detail = sales::create(&mut conn, input).unwrap();
    assert_eq!(detail.sale.plan_id, None);
    assert_eq!(detail.sale.plan_name, None);
    assert_eq!(detail.sale.installments_count, 7);
    assert_eq!(detail.sale.surcharge_bp, 1250);
    assert_eq!(detail.sale.balance_cents, preview.total_financed_cents);
    assert_eq!(detail.sale.status, SaleStatus::Active);
    assert_eq!(detail.sale.paid_cents, pesos(1_000));
    conn.execute(
        "UPDATE settings SET value = '4000' WHERE key = 'late_fee_bp'",
        [],
    )
    .unwrap();
    let reloaded = sales::detail(&conn, detail.sale.id).unwrap();
    assert_eq!(reloaded.sale.late_fee_bp, 2000);
    assert_eq!(reloaded.sale.surcharge_bp, 1250);
    assert_eq!(
        reloaded.sale.total_financed_cents,
        preview.total_financed_cents
    );
}

#[test]
fn custom_financing_validates_terms_before_creating_a_sale() {
    let conn = db::open_in_memory().unwrap();
    let mut input = custom_sale_input(&conn, "custom-2");
    for count in [-1, 0, 241] {
        input.installments_count = Some(count);
        assert!(sales::preview(&conn, &input).is_err());
    }
    for count in [1, 240] {
        input.installments_count = Some(count);
        assert_eq!(
            sales::preview(&conn, &input).unwrap().schedule.len(),
            count as usize
        );
    }
    input.installments_count = Some(7);
    for surcharge in [-1, 100_001] {
        input.surcharge_bp = Some(surcharge);
        assert!(sales::preview(&conn, &input).is_err());
    }
    input.surcharge_bp = None;
    assert_eq!(sales::preview(&conn, &input).unwrap().surcharge_bp, 0);
    input.surcharge_bp = Some(100_000);
    assert!(sales::preview(&conn, &input).is_ok());
    input.surcharge_bp = Some(0);
    input.plan_id = Some(plans::list(&conn, false).unwrap()[0].id);
    assert!(sales::preview(&conn, &input).is_err());
    input.plan_id = None;
    input.installments_count = None;
    assert!(sales::preview(&conn, &input).is_err());
    input.installments_count = Some(7);
    input.price_cents = 101;
    input.down_payment_cents = 0;
    assert!(sales::preview(&conn, &input).is_err());
    assert_eq!(
        super::scalar(&conn, "SELECT COUNT(*) FROM sales", []).unwrap(),
        0
    );
    assert_eq!(
        vehicles::find(&conn, input.vehicle_id).unwrap().status,
        VehicleStatus::Available
    );
}

#[test]
fn multiple_installments_can_be_paid_in_advance_and_reversed_individually() {
    let mut conn = db::open_in_memory().unwrap();
    let mut input = custom_sale_input(&conn, "advance-1");
    input.installments_count = Some(4);
    let detail = sales::create(&mut conn, input).unwrap();
    let ids: Vec<_> = detail.installments.iter().map(|i| i.id).collect();
    let paid_at = fmt_date(today());
    let preview = payments::preview_many(&conn, &ids[..2], &paid_at).unwrap();
    assert!(preview
        .iter()
        .all(|p| !p.is_late && p.suggested_late_fee_cents == 0));
    let after = payments::register_many(
        &mut conn,
        ids[..2]
            .iter()
            .map(|id| payment_input(*id, &paid_at))
            .collect(),
    )
    .unwrap();
    let paid_cents: i64 = detail.installments[..2]
        .iter()
        .map(|i| i.amount_cents)
        .sum();
    assert_eq!(after.sale.paid_installments, 2);
    assert_eq!(
        after.sale.balance_cents,
        detail.sale.balance_cents - paid_cents
    );
    assert_eq!(
        after.sale.next_due_date,
        Some(detail.installments[2].due_date.clone())
    );
    assert_eq!(after.payments.len(), 2);
    assert!(after.payments.iter().all(|p| p.paid_at == paid_at
        && p.method == PaymentMethod::Transfer
        && p.notes.as_deref() == Some("Adelanto de cuotas")));
    let settled = payments::register_many(
        &mut conn,
        ids[2..]
            .iter()
            .map(|id| payment_input(*id, &paid_at))
            .collect(),
    )
    .unwrap();
    assert_eq!(settled.sale.status, SaleStatus::Paid);
    assert_eq!(settled.sale.balance_cents, 0);
    let payment = settled
        .payments
        .iter()
        .find(|p| p.installment_id == ids[1])
        .unwrap();
    let reopened = payments::delete(&mut conn, payment.id).unwrap();
    assert_eq!(reopened.sale.status, SaleStatus::Active);
    assert_eq!(
        reopened.sale.balance_cents,
        detail.installments[1].amount_cents
    );
    assert_eq!(
        reopened.sale.next_due_date,
        Some(detail.installments[1].due_date.clone())
    );
    assert_eq!(reopened.payments.len(), 3);
}

#[test]
fn batch_payment_calculates_and_records_late_fees_per_installment() {
    let mut conn = db::open_in_memory().unwrap();
    let mut input = custom_sale_input(&conn, "advance-2");
    input.installments_count = Some(3);
    input.first_due_date = Some("2026-01-10".into());
    let detail = sales::create(&mut conn, input).unwrap();
    let ids: Vec<_> = detail.installments.iter().map(|i| i.id).collect();
    let preview = payments::preview_many(&conn, &ids, "2026-02-15").unwrap();
    assert!(preview[0].is_late);
    assert!(preview[1].is_late);
    assert!(!preview[2].is_late);
    assert_eq!(preview[2].suggested_late_fee_cents, 0);
    let inputs = preview
        .iter()
        .enumerate()
        .map(|(index, p)| {
            let mut input = payment_input(p.installment_id, "2026-02-15");
            input.late_fee_cents = if index == 0 {
                0
            } else {
                p.suggested_late_fee_cents
            };
            input
        })
        .collect();
    let settled = payments::register_many(&mut conn, inputs).unwrap();
    assert_eq!(settled.sale.status, SaleStatus::Paid);
    assert_eq!(
        settled.sale.late_fees_paid_cents,
        preview[1].suggested_late_fee_cents
    );
    assert_eq!(settled.installments[0].late_fee_cents, 0);
    assert_eq!(
        settled.installments[1].late_fee_cents,
        preview[1].suggested_late_fee_cents
    );
    assert_eq!(settled.installments[2].late_fee_cents, 0);
}

#[test]
fn invalid_batches_do_not_write_any_payments() {
    let mut conn = db::open_in_memory().unwrap();
    let input = custom_sale_input(&conn, "advance-3");
    let detail = sales::create(&mut conn, input).unwrap();
    let input = custom_sale_input(&conn, "advance-4");
    let other = sales::create(&mut conn, input).unwrap();
    let id = detail.installments[0].id;
    let paid_at = fmt_date(today());
    for ids in [
        vec![],
        vec![id, id],
        vec![id; 241],
        vec![id, i64::MAX],
        vec![id, other.installments[0].id],
    ] {
        assert!(payments::preview_many(&conn, &ids, &paid_at).is_err());
        assert!(payments::register_many(
            &mut conn,
            ids.into_iter()
                .map(|id| payment_input(id, &paid_at))
                .collect()
        )
        .is_err());
        assert!(sales::detail(&conn, detail.sale.id)
            .unwrap()
            .payments
            .is_empty());
    }
    let mut invalid_date = payment_input(detail.installments[1].id, "not-a-date");
    assert!(
        payments::register_many(&mut conn, vec![payment_input(id, &paid_at), invalid_date])
            .is_err()
    );
    invalid_date = payment_input(detail.installments[1].id, &paid_at);
    invalid_date.late_fee_cents = -1;
    assert!(
        payments::register_many(&mut conn, vec![payment_input(id, &paid_at), invalid_date])
            .is_err()
    );
    assert!(sales::detail(&conn, detail.sale.id)
        .unwrap()
        .payments
        .is_empty());
    payments::register(&mut conn, payment_input(id, &paid_at)).unwrap();
    assert!(payments::preview_many(&conn, &[id], &paid_at).is_err());
    assert!(payments::register_many(
        &mut conn,
        vec![
            payment_input(detail.installments[1].id, &paid_at),
            payment_input(id, &paid_at)
        ]
    )
    .is_err());
    let after = sales::detail(&conn, detail.sale.id).unwrap();
    assert_eq!(after.payments.len(), 1);
    assert_eq!(after.sale.paid_installments, 1);
    sales::cancel(&mut conn, other.sale.id).unwrap();
    assert!(payments::preview_many(&conn, &[other.installments[0].id], &paid_at).is_err());
    assert!(payments::register_many(
        &mut conn,
        vec![payment_input(other.installments[0].id, &paid_at)]
    )
    .is_err());
}

#[test]
fn batch_payment_rolls_back_if_a_later_write_fails() {
    let mut conn = db::open_in_memory().unwrap();
    let input = custom_sale_input(&conn, "advance-5");
    let detail = sales::create(&mut conn, input).unwrap();
    let ids: Vec<_> = detail.installments.iter().map(|i| i.id).collect();
    conn.execute_batch(&format!(
        "CREATE TEMP TRIGGER reject_second_payment BEFORE INSERT ON payments
         WHEN NEW.installment_id = {} BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
        ids[1]
    ))
    .unwrap();
    assert!(payments::register_many(
        &mut conn,
        ids[..2]
            .iter()
            .map(|id| payment_input(*id, &fmt_date(today())))
            .collect()
    )
    .is_err());
    let after = sales::detail(&conn, detail.sale.id).unwrap();
    assert!(after.payments.is_empty());
    assert!(after
        .installments
        .iter()
        .all(|i| i.paid_at.is_none() && i.paid_amount_cents == 0));
    assert_eq!(after.sale.balance_cents, detail.sale.balance_cents);
    assert_eq!(after.sale.status, SaleStatus::Active);
}

fn partial_payment(installment_id: i64, paid_at: &str, amount_cents: i64) -> PaymentInput {
    let mut input = payment_input(installment_id, paid_at);
    input.amount_cents = Some(amount_cents);
    input
}

#[test]
fn repeated_partial_payments_complete_the_installment_and_undo_preserves_other_payments() {
    let mut conn = db::open_in_memory().unwrap();
    let mut input = custom_sale_input(&conn, "partial-1");
    input.price_cents = pesos(1_000);
    input.down_payment_cents = 0;
    input.installments_count = Some(1);
    input.surcharge_bp = Some(0);
    input.first_due_date = Some("2026-01-10".into());
    let detail = sales::create(&mut conn, input).unwrap();
    let id = detail.installments[0].id;

    let first =
        payments::register(&mut conn, partial_payment(id, "2026-01-08", pesos(300))).unwrap();
    let first_payment_id = first.payments[0].id;
    assert_eq!(first.sale.paid_installments, 0);
    assert_eq!(first.sale.paid_cents, pesos(300));
    assert_eq!(first.sale.balance_cents, pesos(700));
    assert_eq!(first.installments[0].remaining_cents, pesos(700));
    assert_eq!(first.installments[0].paid_at, None);
    let preview = payments::preview(&conn, id, "2026-01-09").unwrap();
    assert_eq!(preview.amount_cents, pesos(1_000));
    assert_eq!(preview.paid_amount_cents, pesos(300));
    assert_eq!(preview.remaining_cents, pesos(700));

    payments::register(&mut conn, partial_payment(id, "2026-01-05", pesos(200))).unwrap();
    let settled = payments::register(&mut conn, payment_input(id, "2026-01-07")).unwrap();
    assert_eq!(settled.sale.status, SaleStatus::Paid);
    assert_eq!(settled.sale.balance_cents, 0);
    assert_eq!(settled.sale.paid_cents, pesos(1_000));
    assert_eq!(settled.sale.paid_installments, 1);
    assert_eq!(settled.payments.len(), 3);
    assert_eq!(
        settled.installments[0].paid_at.as_deref(),
        Some("2026-01-08")
    );
    let reopened = payments::delete(&mut conn, first_payment_id).unwrap();
    assert_eq!(reopened.payments.len(), 2);
    assert_eq!(reopened.sale.status, SaleStatus::Active);
    assert_eq!(reopened.sale.balance_cents, pesos(300));
    assert_eq!(reopened.installments[0].paid_amount_cents, pesos(700));
    assert_eq!(reopened.installments[0].paid_at, None);
    let second_payment_id = reopened
        .payments
        .iter()
        .find(|p| p.amount_cents == pesos(200))
        .unwrap()
        .id;
    let after = payments::delete(&mut conn, second_payment_id).unwrap();
    assert_eq!(after.sale.paid_cents, pesos(500));
    assert_eq!(after.sale.balance_cents, pesos(500));
    assert_eq!(after.payments.len(), 1);
    let reset = payments::delete(&mut conn, after.payments[0].id).unwrap();
    assert_eq!(reset.installments[0].paid_amount_cents, 0);
    assert_eq!(reset.installments[0].remaining_cents, pesos(1_000));
    assert_eq!(reset.sale.balance_cents, pesos(1_000));
}

#[test]
fn partial_payments_reject_zero_negative_and_overpayment_without_changing_history() {
    let mut conn = db::open_in_memory().unwrap();
    let input = custom_sale_input(&conn, "partial-2");
    let detail = sales::create(&mut conn, input).unwrap();
    let id = detail.installments[0].id;
    let paid_at = fmt_date(today());
    let first = payments::register(&mut conn, partial_payment(id, &paid_at, pesos(100))).unwrap();
    let remaining = first.installments[0].remaining_cents;
    for amount in [0, -1, remaining + 1, i64::MAX] {
        assert!(payments::register_many(
            &mut conn,
            vec![
                payment_input(detail.installments[1].id, &paid_at),
                partial_payment(id, &paid_at, amount)
            ]
        )
        .is_err());
        let after = sales::detail(&conn, detail.sale.id).unwrap();
        assert_eq!(after.payments.len(), 1);
        assert_eq!(after.sale.paid_cents, first.sale.paid_cents);
        assert_eq!(after.sale.balance_cents, first.sale.balance_cents);
        assert_eq!(after.installments[0].remaining_cents, remaining);
        assert_eq!(after.installments[1].paid_amount_cents, 0);
    }
}

#[test]
fn mixed_partial_and_full_batches_are_atomic_and_keep_previous_partial_payments() {
    let mut conn = db::open_in_memory().unwrap();
    let input = custom_sale_input(&conn, "partial-3");
    let detail = sales::create(&mut conn, input).unwrap();
    let first_id = detail.installments[0].id;
    let second_id = detail.installments[1].id;
    let paid_at = fmt_date(today());
    let baseline =
        payments::register(&mut conn, partial_payment(first_id, &paid_at, pesos(100))).unwrap();
    conn.execute_batch(&format!(
        "CREATE TEMP TRIGGER reject_mixed_payment BEFORE INSERT ON payments
         WHEN NEW.installment_id = {second_id} BEGIN SELECT RAISE(ABORT, 'test failure'); END;"
    ))
    .unwrap();
    let inputs = || {
        vec![
            partial_payment(first_id, &paid_at, pesos(200)),
            payment_input(second_id, &paid_at),
        ]
    };
    assert!(payments::register_many(&mut conn, inputs()).is_err());
    let after_failure = sales::detail(&conn, detail.sale.id).unwrap();
    assert_eq!(after_failure.payments.len(), 1);
    assert_eq!(after_failure.installments[0].paid_amount_cents, pesos(100));
    assert_eq!(
        after_failure.sale.balance_cents,
        baseline.sale.balance_cents
    );
    conn.execute_batch("DROP TRIGGER reject_mixed_payment")
        .unwrap();
    let after = payments::register_many(&mut conn, inputs()).unwrap();
    assert_eq!(after.payments.len(), 3);
    assert_eq!(after.installments[0].paid_amount_cents, pesos(300));
    assert_eq!(after.installments[0].paid_at, None);
    assert_eq!(after.installments[1].remaining_cents, 0);
    assert!(after.installments[1].paid_at.is_some());
    assert_eq!(after.sale.paid_installments, 1);
    assert_eq!(after.sale.status, SaleStatus::Active);
}

#[test]
fn partial_balances_agree_across_sales_clients_collections_and_dashboard() {
    let mut conn = db::open_in_memory().unwrap();
    let mut input = custom_sale_input(&conn, "partial-4");
    input.price_cents = pesos(9_000);
    input.down_payment_cents = 0;
    input.surcharge_bp = Some(0);
    input.installments_count = Some(3);
    input.first_due_date = Some(fmt_date(today().checked_sub_days(Days::new(40)).unwrap()));
    let detail = sales::create(&mut conn, input).unwrap();
    let after = payments::register(
        &mut conn,
        partial_payment(detail.installments[0].id, &fmt_date(today()), pesos(500)),
    )
    .unwrap();
    assert_eq!(after.sale.paid_cents, pesos(500));
    assert_eq!(after.sale.balance_cents, pesos(8_500));
    assert_eq!(after.sale.overdue_cents, pesos(5_500));
    assert_eq!(after.sale.pending_late_fees_cents, pesos(600));
    let client = clients::detail(&conn, detail.sale.client_id).unwrap();
    assert_eq!(client.sales[0].sale.balance_cents, after.sale.balance_cents);
    assert_eq!(client.sales[0].sale.paid_cents, after.sale.paid_cents);
    let collection = super::collections::unpaid(&conn, today()).unwrap();
    assert_eq!(collection[0].installment.remaining_cents, pesos(2_500));
    assert_eq!(collection[0].installment.pending_late_fee_cents, 0);
    let dashboard = dashboard::build(&conn).unwrap();
    assert_eq!(dashboard.overdue[0].amount_cents, pesos(5_500));
    assert_eq!(dashboard.pending_late_fees[0].amount_cents, pesos(600));
    assert_eq!(dashboard.collected_month[0].amount_cents, pesos(500));

    let mut input = custom_sale_input(&conn, "partial-5");
    input.price_cents = pesos(500);
    input.down_payment_cents = 0;
    input.surcharge_bp = Some(0);
    input.installments_count = Some(1);
    input.first_due_date = Some(fmt_date(today().checked_add_days(Days::new(3)).unwrap()));
    let future_sale = sales::create(&mut conn, input).unwrap();
    payments::register(
        &mut conn,
        partial_payment(
            future_sale.installments[0].id,
            &fmt_date(today()),
            pesos(100),
        ),
    )
    .unwrap();
    let dashboard = dashboard::build(&conn).unwrap();
    assert_eq!(dashboard.upcoming_week[0].amount_cents, pesos(400));
}

#[test]
fn late_fee_is_assessed_once_and_undo_restores_the_correct_decision() {
    let mut conn = db::open_in_memory().unwrap();
    let mut input = custom_sale_input(&conn, "partial-6");
    input.price_cents = pesos(1_000);
    input.down_payment_cents = 0;
    input.surcharge_bp = Some(0);
    input.installments_count = Some(1);
    let due = today().checked_sub_days(Days::new(10)).unwrap();
    input.first_due_date = Some(fmt_date(due));
    let detail = sales::create(&mut conn, input).unwrap();
    let id = detail.installments[0].id;
    let late_date = fmt_date(today());
    payments::register(&mut conn, partial_payment(id, &fmt_date(due), pesos(200))).unwrap();
    let preview = payments::preview(&conn, id, &late_date).unwrap();
    assert_eq!(preview.suggested_late_fee_cents, pesos(200));
    let mut charged = partial_payment(id, &late_date, pesos(200));
    charged.late_fee_cents = preview.suggested_late_fee_cents;
    let after_charge = payments::register(&mut conn, charged).unwrap();
    let charged_payment = after_charge
        .payments
        .iter()
        .find(|p| p.late_fee_cents > 0)
        .unwrap()
        .id;
    assert_eq!(after_charge.sale.late_fees_paid_cents, pesos(200));
    assert_eq!(
        payments::preview(&conn, id, &late_date)
            .unwrap()
            .suggested_late_fee_cents,
        0
    );
    payments::register(&mut conn, partial_payment(id, &late_date, pesos(100))).unwrap();
    let after_undo = payments::delete(&mut conn, charged_payment).unwrap();
    assert_eq!(after_undo.sale.late_fees_paid_cents, 0);
    assert_eq!(
        after_undo.installments[0].pending_late_fee_cents,
        pesos(200)
    );
    assert_eq!(
        payments::preview(&conn, id, &late_date)
            .unwrap()
            .suggested_late_fee_cents,
        pesos(200)
    );
    let waived =
        payments::register(&mut conn, partial_payment(id, &late_date, pesos(100))).unwrap();
    let waiver_id = waived.payments.iter().map(|p| p.id).max().unwrap();
    let subsequent =
        payments::register(&mut conn, partial_payment(id, &late_date, pesos(50))).unwrap();
    let subsequent_id = subsequent.payments.iter().map(|p| p.id).max().unwrap();
    assert_eq!(subsequent.installments[0].pending_late_fee_cents, 0);
    assert_eq!(
        payments::preview(&conn, id, &late_date)
            .unwrap()
            .suggested_late_fee_cents,
        0
    );
    payments::delete(&mut conn, subsequent_id).unwrap();
    assert_eq!(
        payments::preview(&conn, id, &late_date)
            .unwrap()
            .suggested_late_fee_cents,
        0
    );
    payments::delete(&mut conn, waiver_id).unwrap();
    assert_eq!(
        payments::preview(&conn, id, &late_date)
            .unwrap()
            .suggested_late_fee_cents,
        pesos(200)
    );
}

#[test]
fn sale_payments_and_late_fees() {
    let mut conn = db::open_in_memory().unwrap();
    let vehicle = vehicles::create(&conn, &temp_store(), vehicle_input()).unwrap();
    assert_eq!(vehicle.plate.as_deref(), Some("AB123CD"));
    let client = clients::create(&conn, client_input("30.123.456")).unwrap();
    assert_eq!(client.document_number, "30123456");
    assert!(clients::create(&conn, client_input("30123456")).is_err());

    let plan = plans::list(&conn, false)
        .unwrap()
        .into_iter()
        .find(|p| p.installments == 12)
        .unwrap();
    assert_eq!(plan.surcharge_bp, 3000);

    // Primera cuota hace 40 días: las cuotas 1 y 2 quedan vencidas, la 3 pendiente
    let first_due = today().checked_sub_days(Days::new(40)).unwrap();
    let input = SaleInput {
        client_id: client.id,
        vehicle_id: vehicle.id,
        sale_date: fmt_date(first_due),
        currency: Currency::Uyu,
        price_cents: pesos(1_000_000),
        down_payment_cents: pesos(200_000),
        plan_id: Some(plan.id),
        installments_count: None,
        surcharge_bp: None,
        first_due_date: Some(fmt_date(first_due)),
        late_fee_bp: None,
        notes: None,
    };
    let preview = sales::preview(&conn, &input).unwrap();
    assert_eq!(preview.financed_cents, pesos(800_000));
    assert_eq!(preview.total_financed_cents, pesos(1_040_000));
    assert_eq!(preview.schedule.len(), 12);

    let detail = sales::create(&mut conn, input).unwrap();
    assert_eq!(
        vehicles::find(&conn, vehicle.id).unwrap().status,
        VehicleStatus::Sold
    );
    assert_eq!(detail.sale.balance_cents, pesos(1_040_000));
    assert_eq!(detail.sale.late_fee_bp, 2000);
    assert_eq!(detail.installments[0].status, InstallmentStatus::Overdue);
    assert_eq!(detail.sale.overdue_installments, 2);
    let cuota = detail.installments[0].amount_cents;
    assert_eq!(detail.installments[0].pending_late_fee_cents, cuota / 5);

    // Pago en fecha: sin recargo sugerido
    let inst1 = &detail.installments[0];
    let p = payments::preview(&conn, inst1.id, &inst1.due_date).unwrap();
    assert!(!p.is_late);
    assert_eq!(p.suggested_late_fee_cents, 0);
    payments::register(
        &mut conn,
        PaymentInput {
            installment_id: inst1.id,
            amount_cents: None,
            paid_at: inst1.due_date.clone(),
            late_fee_cents: 0,
            method: PaymentMethod::Cash,
            notes: None,
        },
    )
    .unwrap();

    // Pago atrasado: 20% de recargo sugerido
    let inst2 = &detail.installments[1];
    let late_date = fmt_date(
        chrono::NaiveDate::parse_from_str(&inst2.due_date, "%Y-%m-%d")
            .unwrap()
            .checked_add_days(Days::new(3))
            .unwrap(),
    );
    let p = payments::preview(&conn, inst2.id, &late_date).unwrap();
    assert!(p.is_late);
    assert_eq!(p.suggested_late_fee_cents, cuota / 5);
    let after = payments::register(
        &mut conn,
        PaymentInput {
            installment_id: inst2.id,
            amount_cents: None,
            paid_at: late_date,
            late_fee_cents: p.suggested_late_fee_cents,
            method: PaymentMethod::Transfer,
            notes: None,
        },
    )
    .unwrap();
    assert_eq!(after.installments[1].status, InstallmentStatus::PaidLate);
    assert_eq!(after.sale.paid_installments, 2);
    assert_eq!(after.sale.paid_cents, pesos(200_000) + cuota * 2);
    assert_eq!(after.sale.late_fees_paid_cents, cuota / 5);
    assert_eq!(after.sale.balance_cents, pesos(1_040_000) - cuota * 2);
    assert_eq!(after.payments.len(), 2);

    // No se puede pagar dos veces la misma cuota
    assert!(payments::register(
        &mut conn,
        PaymentInput {
            installment_id: inst2.id,
            amount_cents: None,
            paid_at: fmt_date(today()),
            late_fee_cents: 0,
            method: PaymentMethod::Cash,
            notes: None,
        },
    )
    .is_err());

    let dash = dashboard::build(&conn).unwrap();
    assert_eq!(dash.active_sales, 1);
    assert_eq!(dash.available_vehicles, 0);

    // No se puede anular con pagos; tras anular los pagos, sí.
    assert!(sales::cancel(&mut conn, after.sale.id).is_err());
    for payment in &after.payments {
        payments::delete(&mut conn, payment.id).unwrap();
    }
    let cancelled = sales::cancel(&mut conn, after.sale.id).unwrap();
    assert_eq!(cancelled.sale.status, SaleStatus::Cancelled);
    assert_eq!(
        vehicles::find(&conn, vehicle.id).unwrap().status,
        VehicleStatus::Available
    );
}

#[test]
fn cash_sale_is_paid_immediately() {
    let mut conn = db::open_in_memory().unwrap();
    let vehicle = vehicles::create(&conn, &temp_store(), vehicle_input()).unwrap();
    let client = clients::create(&conn, client_input("20111222")).unwrap();
    let detail = sales::create(
        &mut conn,
        SaleInput {
            client_id: client.id,
            vehicle_id: vehicle.id,
            sale_date: fmt_date(today()),
            currency: Currency::Usd,
            price_cents: pesos(15_000),
            down_payment_cents: 0,
            plan_id: None,
            installments_count: None,
            surcharge_bp: None,
            first_due_date: None,
            late_fee_bp: None,
            notes: None,
        },
    )
    .unwrap();
    assert_eq!(detail.sale.status, SaleStatus::Paid);
    assert!(detail.installments.is_empty());
    assert_eq!(detail.sale.paid_cents, pesos(15_000));
    assert_eq!(detail.sale.balance_cents, 0);
    // El vehículo vendido no puede venderse otra vez
    assert!(sales::preview(
        &conn,
        &SaleInput {
            client_id: client.id,
            vehicle_id: vehicle.id,
            sale_date: fmt_date(today()),
            currency: Currency::Usd,
            price_cents: 1,
            down_payment_cents: 0,
            plan_id: None,
            installments_count: None,
            surcharge_bp: None,
            first_due_date: None,
            late_fee_bp: None,
            notes: None,
        }
    )
    .is_err());
}

#[test]
fn plan_simulation_uses_plan_surcharge() {
    let conn = db::open_in_memory().unwrap();
    let sims = plans::simulate(&conn, pesos(10_000)).unwrap();
    let twelve = sims.iter().find(|s| s.plan.installments == 12).unwrap();
    assert_eq!(twelve.total_cents, pesos(13_000));
    assert_eq!(twelve.installment_cents, pesos(1_083));
}

#[test]
fn plan_name_defaults_to_installments() {
    let conn = db::open_in_memory().unwrap();
    let plan = plans::create(
        &conn,
        plans::PlanInput {
            name: None,
            installments: 36,
            surcharge_bp: 9000,
            active: true,
        },
    )
    .unwrap();
    assert_eq!(plan.name, "36 cuotas");
}

#[test]
fn vehicle_cover_is_validated_and_replaced() {
    let conn = db::open_in_memory().unwrap();
    let media = temp_store();
    let source = media.dir().join("photo.png");
    image::RgbImage::new(10, 10).save(&source).unwrap();

    let mut input = vehicle_input();
    input.cover_image = Some("no-existe.jpg".into());
    assert!(vehicles::create(&conn, &media, input).is_err());

    let first = media.import(&source).unwrap();
    let mut input = vehicle_input();
    input.cover_image = Some(first.clone());
    let vehicle = vehicles::create(&conn, &media, input).unwrap();
    assert_eq!(vehicle.cover_thumb, Some(crate::media::thumb_name(&first)));

    // Reemplazar la portada borra el archivo anterior
    let second = media.import(&source).unwrap();
    let mut input = vehicle_input();
    input.cover_image = Some(second.clone());
    vehicles::update(&conn, &media, vehicle.id, input).unwrap();
    assert!(!media.exists(&first));

    // Eliminar el vehículo borra su foto
    vehicles::delete(&conn, &media, vehicle.id).unwrap();
    assert!(!media.exists(&second));
}

#[test]
fn searches_ignore_accents_and_word_order() {
    let mut conn = db::open_in_memory().unwrap();
    let media = temp_store();
    let vehicle = vehicles::create(&conn, &media, vehicle_input()).unwrap();
    let mut input = client_input("4.680.132-1");
    input.first_name = "Andrés".into();
    input.last_name = "Huelmo".into();
    let client = clients::create(&conn, input).unwrap();
    clients::create(&conn, client_input("1234567")).unwrap();

    assert_eq!(
        clients::list(&conn, Some("huelmo andres".into()))
            .unwrap()
            .len(),
        1
    );
    assert_eq!(clients::list(&conn, Some("perez".into())).unwrap().len(), 1);

    let plan = plans::list(&conn, false).unwrap().remove(0);
    sales::create(
        &mut conn,
        SaleInput {
            client_id: client.id,
            vehicle_id: vehicle.id,
            sale_date: fmt_date(today()),
            currency: Currency::Usd,
            price_cents: pesos(20_000),
            down_payment_cents: pesos(5_000),
            plan_id: Some(plan.id),
            installments_count: None,
            surcharge_bp: None,
            first_due_date: Some(fmt_date(today())),
            late_fee_bp: None,
            notes: None,
        },
    )
    .unwrap();

    // Cobranzas: por nombre sin tilde, por documento y por patente
    let due = |search: &str| {
        super::collections::list(
            &conn,
            &super::collections::DueFilter {
                scope: crate::domain::status::DueScope::Unpaid,
                days: None,
                search: Some(search.into()),
            },
            today(),
        )
        .unwrap()
        .len()
    };
    assert_eq!(due("andres"), plan.installments as usize);
    assert_eq!(due("4680"), plan.installments as usize);
    assert_eq!(due("ab123cd"), plan.installments as usize);
    assert_eq!(due("garcia"), 0);

    let results = super::search::quick_search(&conn, "corolla").unwrap();
    assert_eq!(results.vehicles.len(), 1);
    assert_eq!(results.sales.len(), 1);
    assert!(results.clients.is_empty());
    assert!(super::search::quick_search(&conn, "  ")
        .unwrap()
        .vehicles
        .is_empty());
}
