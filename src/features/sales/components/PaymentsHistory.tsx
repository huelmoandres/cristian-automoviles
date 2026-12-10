import { HandCoins, Undo2 } from "lucide-react";
import { useState } from "react";
import type { Installment } from "@/bindings/Installment";
import type { Payment } from "@/bindings/Payment";
import { Button } from "@/components/ui/button";
import { Card, CardHeader } from "@/components/ui/card";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { EmptyState } from "@/components/ui/page";
import { Table, TBody, TD, TH, THead, TR } from "@/components/ui/table";
import { useDeletePayment } from "@/features/payments/hooks";
import { formatDate, formatMoney } from "@/lib/format";
import { PAYMENT_METHOD_LABEL } from "@/lib/labels";

export function PaymentsHistory({
  payments,
  installments,
  currency,
}: {
  payments: Payment[];
  installments: Installment[];
  currency: string;
}) {
  const [undoing, setUndoing] = useState<Payment | null>(null);
  const remove = useDeletePayment(() => setUndoing(null));
  const money = (cents: number) => formatMoney(cents, currency);
  const installmentsById = new Map(installments.map((i) => [i.id, i]));

  return (
    <Card>
      <CardHeader
        title="Pagos registrados"
        description="Pagos y adelantos de cuotas, con sus recargos"
      />
      {payments.length === 0 ? (
        <EmptyState icon={HandCoins} title="Todavía no hay pagos de cuotas" />
      ) : (
        <Table>
          <THead>
            <tr>
              <TH>Fecha</TH>
              <TH>Cuota</TH>
              <TH>Medio</TH>
              <TH className="text-right">Importe</TH>
              <TH className="text-right">Recargo</TH>
              <TH className="text-right">Total</TH>
              <TH />
            </tr>
          </THead>
          <TBody>
            {payments.map((p) => {
              const installment = installmentsById.get(p.installmentId);
              const isPartial = installment != null && p.amountCents < installment.amountCents;
              const isAdvance = installment != null && p.paidAt < installment.dueDate;
              const label = isAdvance
                ? isPartial
                  ? "Adelanto parcial"
                  : "Adelanto"
                : isPartial
                  ? "Pago parcial"
                  : null;

              return (
                <TR key={p.id}>
                  <TD>{formatDate(p.paidAt)}</TD>
                  <TD>
                    N° {p.installmentNumber}
                    {label && (
                      <div
                        className={isAdvance ? "text-xs text-green-700" : "text-xs text-blue-700"}
                      >
                        {label}
                      </div>
                    )}
                  </TD>
                  <TD>
                    {PAYMENT_METHOD_LABEL[p.method]}
                    {p.notes && <div className="text-xs text-slate-500">{p.notes}</div>}
                  </TD>
                  <TD className="text-right">{money(p.amountCents)}</TD>
                  <TD className="text-right">{p.lateFeeCents > 0 ? money(p.lateFeeCents) : "—"}</TD>
                  <TD className="text-right font-medium">
                    {money(p.amountCents + p.lateFeeCents)}
                  </TD>
                  <TD className="text-right">
                    <Button size="sm" variant="ghost" onClick={() => setUndoing(p)}>
                      <Undo2 /> Anular
                    </Button>
                  </TD>
                </TR>
              );
            })}
          </TBody>
        </Table>
      )}
      <ConfirmDialog
        open={undoing != null}
        onClose={() => setUndoing(null)}
        onConfirm={() => undoing && remove.mutate(undoing.id)}
        loading={remove.isPending}
        title="Anular pago"
        confirmLabel="Anular pago"
      >
        Se anulará únicamente este pago de la cuota N° {undoing?.installmentNumber}. Los demás
        abonos se conservarán y se recalculará el saldo pendiente.
      </ConfirmDialog>
    </Card>
  );
}
