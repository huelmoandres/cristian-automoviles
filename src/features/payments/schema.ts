import { z } from "zod";
import type { PaymentInput } from "@/bindings/PaymentInput";
import { LIMITS, PAYMENT_METHOD } from "@/lib/constants";
import { todayIso } from "@/lib/format";
import { emptyToNull, zv } from "@/lib/validation";

export const paymentSchema = z.object({
  paidAt: zv.isoDate(),
  method: z.enum(PAYMENT_METHOD),
  installmentCount: z
    .string()
    .regex(/^\d+$/, "Elegí la cantidad de cuotas")
    .refine((v) => Number(v) >= 1 && Number(v) <= LIMITS.MAX_INSTALLMENTS, "Cantidad inválida"),
  installments: z
    .array(
      z
        .object({
          installmentId: z.number().int().positive(),
          previewPaidAt: z.string(),
          remainingCents: z.number().int().positive(),
          amountCents: zv
            .money("Ingresá el importe a pagar")
            .refine((v) => (v ?? 0) > 0, "El importe debe ser mayor a cero")
            .refine((v) => v == null || Number.isSafeInteger(v), "Importe inválido"),
          lateFeeCents: zv.money("Ingresá el recargo (0 si no corresponde)"),
        })
        .superRefine((v, ctx) => {
          if ((v.amountCents ?? 0) > v.remainingCents) {
            ctx.addIssue({
              code: "custom",
              path: ["amountCents"],
              message: "El importe no puede superar el saldo de la cuota",
            });
          }
        }),
    )
    .min(1)
    .max(LIMITS.MAX_INSTALLMENTS),
  notes: zv.optionalText(),
});

export type PaymentValues = z.infer<typeof paymentSchema>;

export const defaultPayment = (): PaymentValues => ({
  paidAt: todayIso(),
  method: PAYMENT_METHOD.CASH,
  installmentCount: "1",
  installments: [],
  notes: "",
});

export function paymentsToInput(v: PaymentValues): PaymentInput[] {
  return v.installments.map((i) => ({
    installmentId: i.installmentId,
    amountCents: i.amountCents,
    paidAt: v.paidAt,
    method: v.method,
    lateFeeCents: i.lateFeeCents ?? 0,
    notes: emptyToNull(v.notes),
  }));
}
