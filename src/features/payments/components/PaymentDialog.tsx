import { zodResolver } from "@hookform/resolvers/zod";
import { AlertTriangle, CheckCircle2 } from "lucide-react";
import { useEffect } from "react";
import { useForm, useWatch } from "react-hook-form";
import type { PaymentPreview } from "@/bindings/PaymentPreview";
import { DateField, MoneyField, SelectField, TextareaField } from "@/components/form/fields";
import { FormError } from "@/components/form/form-error";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Dialog, DialogFooter } from "@/components/ui/dialog";
import { Field } from "@/components/ui/field";
import { ValueBox } from "@/components/ui/value-box";
import { useSale } from "@/features/sales/hooks";
import { DEFAULT_CURRENCY } from "@/lib/constants";
import { formatDate, formatMoney, formatPercent, plural } from "@/lib/format";
import { PAYMENT_METHOD_LABEL, toOptions } from "@/lib/labels";
import { usePaymentsPreview, useRegisterPayments } from "../hooks";
import { defaultPayment, paymentSchema, paymentsToInput, type PaymentValues } from "../schema";

const methodOptions = toOptions(PAYMENT_METHOD_LABEL);

/** Datos de la cuota a cobrar, para el encabezado del diálogo. */
export type PaymentTarget = {
  saleId: number;
  installmentId: number;
  number: number;
  installmentsCount: number;
  clientName: string;
  vehicleLabel: string;
};

export function PaymentDialog({
  target,
  onClose,
}: {
  target: PaymentTarget | null;
  onClose: () => void;
}) {
  return (
    <Dialog
      open={target != null}
      onClose={onClose}
      title="Registrar pago o adelanto"
      description={target ? `${target.clientName} · ${target.vehicleLabel}` : undefined}
    >
      {target && <PaymentForm key={target.installmentId} target={target} onDone={onClose} />}
    </Dialog>
  );
}

function PaymentForm({ target, onDone }: { target: PaymentTarget; onDone: () => void }) {
  const { control, handleSubmit, setValue, getValues } = useForm<PaymentValues>({
    resolver: zodResolver(paymentSchema),
    defaultValues: defaultPayment(),
  });
  const [paidAt, installmentCount, fees] = useWatch({
    control,
    name: ["paidAt", "installmentCount", "installments"],
  });
  const sale = useSale(target.saleId);
  const available = (sale.data?.installments ?? []).filter(
    (i) => i.paidAt == null && i.number >= target.number,
  );
  const count = Number(installmentCount);
  const validSelection =
    available[0]?.id === target.installmentId &&
    Number.isInteger(count) &&
    count >= 1 &&
    count <= available.length;
  const installmentIds = validSelection ? available.slice(0, count).map((i) => i.id) : [];
  const preview = usePaymentsPreview(installmentIds, paidAt);
  const previews = preview.data;
  const firstPreview = previews?.[0];
  const register = useRegisterPayments(onDone);
  const ready =
    validSelection &&
    !preview.isFetching &&
    !preview.error &&
    previews?.length === installmentIds.length &&
    fees.length === installmentIds.length &&
    fees.every(
      (fee, index) =>
        fee.installmentId === installmentIds[index] &&
        fee.previewPaidAt === paidAt &&
        fee.remainingCents === previews?.[index]?.remainingCents,
    );
  const amount = fees.reduce((sum, fee) => sum + (fee.amountCents ?? 0), 0);
  const totalLateFee = fees.reduce((sum, fee) => sum + (fee.lateFeeCents ?? 0), 0);
  const currency = previews?.[0]?.currency ?? sale.data?.sale.currency ?? DEFAULT_CURRENCY;

  // Bind the editable amounts to the date and balances used for this preview.
  useEffect(() => {
    if (preview.data) {
      const previous = new Map(getValues("installments").map((i) => [i.installmentId, i]));
      setValue(
        "installments",
        preview.data.map((p) => {
          const prior = previous.get(p.installmentId);
          return {
            installmentId: p.installmentId,
            previewPaidAt: paidAt,
            remainingCents: p.remainingCents,
            amountCents:
              prior?.remainingCents === p.remainingCents ? prior.amountCents : p.remainingCents,
            lateFeeCents: p.suggestedLateFeeCents,
          };
        }),
      );
    }
  }, [preview.data, paidAt, setValue, getValues]);

  return (
    <form
      onSubmit={handleSubmit((v) => {
        if (ready) register.mutate(paymentsToInput(v));
      })}
      noValidate
    >
      <div className="grid grid-cols-2 gap-4">
        <SelectField
          control={control}
          name="installmentCount"
          label="Cantidad de cuotas a cobrar"
          required
          disabled={!available.length || register.isPending}
          options={available.map((_, index) => ({
            value: String(index + 1),
            label: plural(index + 1, "cuota", "cuotas"),
          }))}
          hint={`Desde la cuota ${target.number} de ${target.installmentsCount}. Podés incluir cuotas que todavía no vencieron.`}
          className="col-span-2"
        />
        <DateField control={control} name="paidAt" label="Fecha de pago" required />
        <SelectField
          control={control}
          name="method"
          label="Medio de pago"
          options={methodOptions}
        />
      </div>

      {previews?.length === 1 && firstPreview && <LatenessNotice preview={firstPreview} />}
      {previews && previews.length > 1 && (
        <Alert
          tone={previews.some((p) => p.isLate) ? "amber" : "green"}
          icon={previews.some((p) => p.isLate) ? AlertTriangle : CheckCircle2}
          className="mt-4"
        >
          Se registrarán {plural(previews.length, "cuota", "cuotas")} con esta fecha y medio de
          pago. Las cuotas adelantadas no generan recargo por mora.
        </Alert>
      )}
      <p className="mt-4 text-sm text-slate-500">
        Para registrar un pago parcial, reducí el importe a pagar de la cuota. El resto quedará
        pendiente.
      </p>

      {previews && (
        <div className="mt-4 max-h-80 space-y-3 overflow-y-auto">
          {previews.map((p, index) => (
            <div
              key={p.installmentId}
              className="grid grid-cols-2 gap-4 rounded-lg bg-slate-50 p-3"
            >
              <div className="space-y-1 text-sm">
                <p className="font-medium">Cuota {p.number}</p>
                <p className="text-slate-500">Vence {formatDate(p.dueDate)}</p>
                <p className="font-medium">Saldo: {formatMoney(p.remainingCents, p.currency)}</p>
                {p.paidAmountCents > 0 && (
                  <p className="text-slate-500">
                    Abonado: {formatMoney(p.paidAmountCents, p.currency)} de{" "}
                    {formatMoney(p.amountCents, p.currency)}
                  </p>
                )}
                {paidAt < p.dueDate && <p className="text-green-700">Adelanto de cuota</p>}
              </div>
              <MoneyField
                control={control}
                name={`installments.${index}.amountCents`}
                label={`Importe a pagar · cuota ${p.number}`}
                required
                currency={p.currency}
                hint={
                  fees[index]?.amountCents != null && fees[index].amountCents < p.remainingCents
                    ? `Quedará pendiente: ${formatMoney(p.remainingCents - fees[index].amountCents, p.currency)}`
                    : "Podés pagar el saldo completo o una parte"
                }
              />
              <MoneyField
                control={control}
                name={`installments.${index}.lateFeeCents`}
                label={`Recargo por mora · cuota ${p.number}`}
                currency={p.currency}
                hint={`Sugerido: ${formatMoney(p.suggestedLateFeeCents, p.currency)}. Podés ajustarlo o condonarlo.`}
                className="col-span-2"
              />
            </div>
          ))}
        </div>
      )}

      <div className="mt-4 grid grid-cols-2 gap-4">
        <Field label="Importe a pagar">
          <ValueBox>{ready ? formatMoney(amount, currency) : "—"}</ValueBox>
        </Field>
        <Field label="Total a cobrar">
          <ValueBox highlight>
            {ready ? formatMoney(amount + totalLateFee, currency) : "—"}
          </ValueBox>
        </Field>
        <TextareaField control={control} name="notes" label="Notas" className="col-span-2" />
      </div>

      <div className="mt-3">
        <FormError error={sale.error ?? preview.error ?? register.error} />
        {sale.data && !validSelection && (
          <Alert tone="amber" icon={AlertTriangle}>
            Las cuotas pendientes cambiaron. Cerrá este diálogo y volvé a elegir la cuota a cobrar.
          </Alert>
        )}
      </div>

      <DialogFooter>
        <Button variant="outline" onClick={onDone} disabled={register.isPending}>
          Cancelar
        </Button>
        <Button type="submit" loading={register.isPending} disabled={!ready}>
          Registrar pago
        </Button>
      </DialogFooter>
    </form>
  );
}

function LatenessNotice({ preview: p }: { preview: PaymentPreview }) {
  if (!p.isLate) {
    return (
      <Alert tone="green" icon={CheckCircle2} className="mt-4">
        {p.daysLate === 0
          ? "Pago anticipado o en término, sin recargo por mora."
          : "Pago dentro de los días de gracia, sin recargo por mora."}
      </Alert>
    );
  }
  if (p.suggestedLateFeeCents === 0) {
    return (
      <Alert tone="amber" icon={AlertTriangle} className="mt-4">
        La cuota está vencida. No hay recargo adicional por mora sugerido para este pago.
      </Alert>
    );
  }
  return (
    <Alert tone="amber" icon={AlertTriangle} className="mt-4">
      Pago fuera de término: {plural(p.daysLate, "día", "días")} de atraso
      {p.graceDays > 0 && ` (con ${plural(p.graceDays, "día", "días")} de gracia)`}. Corresponde un
      recargo del {formatPercent(p.lateFeeBp)}.
    </Alert>
  );
}
