Suppliers need an approval of our quality team, and it ends some day. The labels should show that.

When all approvals of a supplier (`SupplierApproval`) ended before today, `supplier_label()` in
`depot/services/catalog/labels.py` adds a remark: `Nordlicht GmbH (DE), approval expired`. A supplier
without any approval gets none. Add tests for it.
