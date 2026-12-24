record Item@1 sku:Text count:I64 unit:I64
record Problem@1 code:I64 message:Text
record Stock@1 sku:Text quantity:I64
record Quote@1 gross:I64 reserve:I64
record Invoice@1 sku:Text count:I64 gross:I64 reserve:I64 available:I64
record Invoice@2 sku:Text count:I64 gross:I64 reserve:I64 available:I64 tier:Text

package tax
package stock
package billing stock tax
package orders stock billing
package orders2 stock billing
package desk orders orders2
output tax rate:I64
output stock item:Item@1 problem:Problem@1 ledger:Stock@1
output billing quote:Quote@1
output orders order:Invoice@1 error:Problem@1
output orders2 order:Invoice@2
output desk order:Invoice@2
root desk