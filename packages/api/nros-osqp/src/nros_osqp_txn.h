/* nros_osqp_txn.h -- the arena's transactions, private to nano-ros's OSQP build.
 *
 * Between nros_osqp_txn_begin and nros_osqp_txn_end every block the arena hands
 * out is logged. An allocation the arena cannot serve then longjmps to `env`
 * instead of returning NULL, and nros_osqp_txn_rollback gives every logged
 * block back. Only osqp_setup and osqp_solve (nros_osqp_txn.c) open one.
 */
#ifndef NROS_OSQP_TXN_H
#define NROS_OSQP_TXN_H

#include <setjmp.h>

void nros_osqp_txn_begin(jmp_buf* env);
void nros_osqp_txn_end(void);
void nros_osqp_txn_rollback(void);

#endif /* NROS_OSQP_TXN_H */
