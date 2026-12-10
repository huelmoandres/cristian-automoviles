ALTER TABLE payments ADD COLUMN late_fee_assessed INTEGER NOT NULL DEFAULT 0
    CHECK (late_fee_assessed IN (0, 1));

-- Preserve previous charges and waivers when upgrading existing payments.
UPDATE payments SET late_fee_assessed = 1
WHERE late_fee_cents > 0 OR EXISTS (
    SELECT 1 FROM installments i JOIN sales s ON s.id = i.sale_id
    WHERE i.id = payments.installment_id
      AND payments.paid_at > date(i.due_date, '+' || s.grace_days || ' days')
);

CREATE INDEX idx_payments_late_fee_assessed ON payments (installment_id)
    WHERE late_fee_assessed = 1;
